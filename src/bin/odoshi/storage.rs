//! Keeps the stored log in flash.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use esp_hal::Blocking;
use esp_hal::flash::{self, Flash};
use esp_hal::peripherals::FLASH;
use odoshi::START_LINE;
use odoshi::flash_log::{FlashLog, LogFlash};
use odoshi::report::{LINE_CAPACITY, Line, format_dropped, format_line};

use crate::output::STORAGE_QUEUE;

/// Where the log starts in flash: the `spiffs` partition.
const LOG_START: u32 = 0x91_0000;

const LOG_SIZE: u32 = 0x10_0000;

/// Words in the largest access: a record with a full line behind its header.
const MAX_WORDS: usize = 1 + LINE_CAPACITY / 4;

/// The stored log, or `None` if it could not be opened. Whoever holds the lock has flash to itself.
pub static LOG: Mutex<CriticalSectionRawMutex, Option<FlashLog<LogRegion>>> = Mutex::new(None);

/// Raised at the first flash error.
pub static LOG_ERROR: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Whether flash has failed. Nothing is written after that, because the write could land on cells
/// that a failed one left partly written.
static FAILED: AtomicBool = AtomicBool::new(false);

/// Where the runs before this one end in the log.
static EARLIER_RUNS_END: AtomicU32 = AtomicU32::new(0);

/// Events written or discarded since start, wrapping around.
static FINISHED: AtomicU32 = AtomicU32::new(0);

/// The part of flash that holds the log.
pub struct LogRegion(Flash<'static, Blocking>);

impl LogFlash for LogRegion {
    type Error = flash::Error;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        let mut words = [0; MAX_WORDS];
        let words = &mut words[..bytes.len() / 4];
        self.0.read(LOG_START + offset, words)?;
        for (bytes, word) in bytes.as_chunks_mut().0.iter_mut().zip(words) {
            *bytes = word.to_ne_bytes();
        }
        Ok(())
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        let mut words = [0; MAX_WORDS];
        let words = &mut words[..bytes.len() / 4];
        for (word, bytes) in words.iter_mut().zip(bytes.as_chunks().0) {
            *word = u32::from_ne_bytes(*bytes);
        }
        // SAFETY: the log stays within its own partition, which is never mapped as code or data.
        unsafe { self.0.write(LOG_START + offset, words) }
    }
}

/// Opens the log. Call it once, before the tasks are spawned.
pub async fn open(flash: FLASH<'static>) {
    let log = Flash::new(flash, flash::Config::default())
        .ok()
        .and_then(|flash| FlashLog::open(LogRegion(flash), LOG_SIZE).ok());
    match log {
        Some(log) => {
            EARLIER_RUNS_END.store(log.end(), Ordering::Relaxed);
            *LOG.lock().await = Some(log);
        }
        None => report_failure(),
    }
}

/// The first line at or after `from` stored by an earlier run, and the offset to continue from.
pub async fn next_earlier_line(from: u32) -> Option<(Line, u32)> {
    let mut log = LOG.lock().await;
    let until = EARLIER_RUNS_END.load(Ordering::Relaxed);
    log.as_mut()?.next_line(from, until).unwrap_or_else(|_| {
        report_failure();
        None
    })
}

/// Whether every event emitted so far has been written or discarded.
#[expect(dead_code, reason = "only a move has to wait for this")]
pub fn all_stored() -> bool {
    FINISHED.load(Ordering::Relaxed) == STORAGE_QUEUE.accepted()
}

/// Stores every event. Once flash has failed or the log is full, it only empties the queue.
#[embassy_executor::task]
pub async fn store_task() {
    store(START_LINE).await;
    loop {
        let event = STORAGE_QUEUE.receive().await;
        let dropped = STORAGE_QUEUE.take_dropped();
        if dropped > 0 {
            store(&format_dropped(dropped)).await;
        }
        store(&format_line(&event)).await;
        FINISHED.fetch_add(1, Ordering::Relaxed);
        // Nothing above waits while events are queued, which would hold up every other task.
        yield_now().await;
    }
}

async fn store(line: &str) {
    let mut log = LOG.lock().await;
    if FAILED.load(Ordering::Relaxed) {
        return;
    }
    if let Some(log) = log.as_mut()
        && log.append(line).is_err()
    {
        report_failure();
    }
}

fn report_failure() {
    if !FAILED.swap(true, Ordering::Relaxed) {
        LOG_ERROR.signal(());
    }
}
