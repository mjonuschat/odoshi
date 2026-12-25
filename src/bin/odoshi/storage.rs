//! Keeps the stored log in flash.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use odoshi::START_LINE;
use odoshi::flash_log::FlashLog;
use odoshi::report::{Line, format_dropped, format_line};

use crate::flash::{FlashError, Region};
use crate::output::STORAGE_QUEUE;

const LOG_START: u32 = 0x91_0000;
const LOG_SIZE: u32 = 0x10_0000;

/// The first byte behind the log.
pub const LOG_END: u32 = LOG_START + LOG_SIZE;

/// The start of the `spiffs` partition.
// SAFETY: the partition is never mapped as code or data.
const LOG_REGION: Region = unsafe { Region::new(LOG_START, LOG_SIZE) };

/// The stored log, or `None` if it could not be opened. Whoever holds the lock has flash to itself.
pub static LOG: Mutex<CriticalSectionRawMutex, Option<FlashLog<Region>>> = Mutex::new(None);

/// Raised at the first flash error.
pub static LOG_ERROR: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Whether flash has failed. Nothing is written after that, because the write could land on cells
/// that a failed one left partly written.
static FAILED: AtomicBool = AtomicBool::new(false);

/// Where the runs before this one end in the log.
static EARLIER_RUNS_END: AtomicU32 = AtomicU32::new(0);

/// Events written or discarded since start, wrapping around.
static FINISHED: AtomicU32 = AtomicU32::new(0);

/// Opens the log. Call it once, before the tasks are spawned.
pub async fn open() {
    match FlashLog::open(LOG_REGION, LOG_SIZE) {
        Ok(log) => {
            EARLIER_RUNS_END.store(log.end(), Ordering::Relaxed);
            *LOG.lock().await = Some(log);
        }
        Err(FlashError) => report_failure(),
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
