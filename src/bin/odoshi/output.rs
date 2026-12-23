//! Hands events to the serial port and the stored log, and replays earlier runs.

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_futures::select::{Either3, select3};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use esp_hal::Async;
use esp_hal::uart::UartTx;
use odoshi::START_LINE;
use odoshi::report::{Event, format_dropped, format_line};

use crate::storage;

static SERIAL_QUEUE: EventQueue<64> = EventQueue::new();

/// Events waiting to be stored.
pub static STORAGE_QUEUE: EventQueue<512> = EventQueue::new();

/// Says whether to print the runs stored before this one. Set once.
pub static REPLAY: Signal<CriticalSectionRawMutex, bool> = Signal::new();

/// Events on their way to one destination.
pub struct EventQueue<const N: usize> {
    events: Channel<CriticalSectionRawMutex, Event, N>,
    /// Events taken in since start, wrapping around.
    accepted: AtomicU32,
    /// Events lost to a full queue since the last `dropped` line.
    dropped: AtomicU32,
}

impl<const N: usize> EventQueue<N> {
    const fn new() -> Self {
        Self {
            events: Channel::new(),
            accepted: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
        }
    }

    fn push(&self, event: Event) -> bool {
        let sent = self.events.try_send(event).is_ok();
        let counter = if sent { &self.accepted } else { &self.dropped };
        counter.fetch_add(1, Ordering::Relaxed);
        sent
    }

    fn has_room(&self) -> bool {
        self.events.free_capacity() >= 1
    }

    /// Waits for the next event.
    pub async fn receive(&self) -> Event {
        self.events.receive().await
    }

    /// How many events were taken in since start, wrapping around.
    pub fn accepted(&self) -> u32 {
        self.accepted.load(Ordering::Relaxed)
    }

    /// How many events were lost since the last call.
    pub fn take_dropped(&self) -> u32 {
        self.dropped.swap(0, Ordering::Relaxed)
    }
}

/// Queues `event` for the serial port and for the stored log. False if either queue was full.
pub fn emit(event: Event) -> bool {
    let printed = SERIAL_QUEUE.push(event);
    let stored = STORAGE_QUEUE.push(event);
    printed && stored
}

/// Whether [`emit`] would succeed now.
pub fn has_room() -> bool {
    SERIAL_QUEUE.has_room() && STORAGE_QUEUE.has_room()
}

/// Prints every event, and the earlier runs when [`REPLAY`] asks for them.
#[embassy_executor::task]
pub async fn serial_task(mut uart: UartTx<'static, Async>) {
    write_all(&mut uart, START_LINE).await;
    loop {
        match select3(
            storage::LOG_ERROR.wait(),
            REPLAY.wait(),
            SERIAL_QUEUE.receive(),
        )
        .await
        {
            Either3::First(()) => write_all(&mut uart, "log error\r\n").await,
            Either3::Second(true) => replay(&mut uart).await,
            Either3::Second(false) => {}
            Either3::Third(event) => {
                let dropped = SERIAL_QUEUE.take_dropped();
                if dropped > 0 {
                    write_all(&mut uart, &format_dropped(dropped)).await;
                }
                write_all(&mut uart, &format_line(&event)).await;
            }
        }
    }
}

async fn replay(uart: &mut UartTx<'static, Async>) {
    write_all(uart, "stored log\r\n").await;
    let mut offset = 0;
    while let Some((line, next)) = storage::next_earlier_line(offset).await {
        write_all(uart, &line).await;
        offset = next;
    }
    write_all(uart, "end of stored log\r\n").await;
}

/// Sends all of `text`, which can take several writes because one may accept only a part.
async fn write_all(uart: &mut UartTx<'static, Async>, text: &str) {
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        let sent = uart
            .write_async(rest)
            .await
            .expect("UART writes do not fail");
        rest = &rest[sent..];
    }
}
