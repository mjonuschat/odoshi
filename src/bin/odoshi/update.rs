//! Takes a new firmware over Wi-Fi. For test builds only: whoever reaches the feeder can replace
//! its firmware.
//!
//! The sender connects to port 3232, sends the length of the image as four bytes, little end
//! first, and then the image. The answer is one line.

use core::sync::atomic::Ordering;

use embassy_net::Stack;
use embassy_net::tcp::TcpSocket;
use embassy_time::{Duration, Timer};
use esp_bootloader_esp_idf::ota_updater::OtaUpdater;
use esp_bootloader_esp_idf::partitions::PARTITION_TABLE_MAX_LEN;

use crate::{flash, motor, storage};

const PORT: u16 = 3232;

const SECTOR: usize = 4096;

/// Longest wait for the next bytes.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);

/// Time between two sectors, in which everything else catches up.
const BREATHE: Duration = Duration::from_millis(5);

/// A sector as the flash driver wants it: in RAM and aligned to words.
#[repr(align(4))]
struct Sector([u8; SECTOR]);

/// Waits for new firmware, writes it beside the running one and starts it.
#[embassy_executor::task]
pub async fn update_task(stack: Stack<'static>) {
    let (mut rx, mut tx) = ([0; SECTOR], [0; 128]);
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        socket.set_timeout(Some(SILENCE_LIMIT));
        if socket.accept(PORT).await.is_err() {
            Timer::after_secs(1).await;
            continue;
        }
        let result = receive(&mut socket).await;
        let answer = match result {
            Ok(()) => "ok, restarting\n",
            Err(reason) => reason,
        };
        // Without the answer the sender cannot know, but nothing else depends on it.
        let _ = socket.write(answer.as_bytes()).await;
        let _ = socket.flush().await;
        socket.close();
        Timer::after_secs(1).await;
        if result.is_ok() {
            esp_hal::system::software_reset();
        }
        socket.abort();
    }
}

async fn receive(socket: &mut TcpSocket<'_>) -> Result<(), &'static str> {
    let mut length = [0; 4];
    read_exactly(socket, &mut length).await?;
    let length = u32::from_le_bytes(length) as usize;

    // The motor task takes this before it moves, and waits for it as long as this takes.
    let _log = storage::LOG.lock().await;
    if motor::MOTOR_ON.load(Ordering::Relaxed) {
        return Err("the motor is on, tap Load first\n");
    }

    let mut table = [0; PARTITION_TABLE_MAX_LEN];
    let mut sector = Sector([0xFF; SECTOR]);
    let mut at = 0;
    while at < length {
        let take = SECTOR.min(length - at);
        sector.0.fill(0xFF);
        read_exactly(socket, &mut sector.0[..take]).await?;
        write(
            &mut table,
            at,
            &sector.0[..take.next_multiple_of(4)],
            length,
        )?;
        at += take;
        Timer::after(BREATHE).await;
    }
    with_updater(&mut table, |updater| {
        updater
            .activate_next_partition()
            .map_err(|_| "the new firmware could not be selected\n")
    })
}

/// Erases one sector of the other app partition and writes `bytes` to it.
fn write(
    table: &mut [u8; PARTITION_TABLE_MAX_LEN],
    at: usize,
    bytes: &[u8],
    length: usize,
) -> Result<(), &'static str> {
    with_updater(table, |updater| {
        let (mut partition, _) = updater.next_partition().map_err(|_| "no partition\n")?;
        if at == 0 && !odoshi::update::fits(bytes, length, partition.capacity()) {
            return Err("not a firmware image for this feeder\n");
        }
        // A last sector can be short, but it is erased whole.
        let from = at as u32;
        motor::flash_stall(|| {
            partition
                .erase(from, from + SECTOR as u32)
                .and_then(|()| partition.write(from, bytes))
        })
        .map_err(|_| "flash could not be written\n")
    })
}

fn with_updater(
    table: &mut [u8; PARTITION_TABLE_MAX_LEN],
    action: impl FnOnce(&mut OtaUpdater<'_, '_>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    flash::with_driver(|driver| {
        let mut updater = OtaUpdater::new(driver, table).map_err(|_| "no partition table\n")?;
        action(&mut updater)
    })
    .ok_or("no flash\n")?
}

async fn read_exactly(socket: &mut TcpSocket<'_>, mut into: &mut [u8]) -> Result<(), &'static str> {
    while !into.is_empty() {
        match socket.read(into).await {
            Ok(length @ 1..) => into = &mut into[length..],
            _ => return Err("the image did not arrive\n"),
        }
    }
    Ok(())
}
