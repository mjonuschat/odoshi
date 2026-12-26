//! Takes new firmware from the update page and starts it.

use core::cell::Cell;
use core::sync::atomic::Ordering;

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Timer, with_timeout};
use esp_bootloader_esp_idf::ota_updater::OtaUpdater;
use esp_bootloader_esp_idf::partitions::PARTITION_TABLE_MAX_LEN;
use odoshi::screen::View;
use odoshi::update::{Check, fits, percent};
use picoserve::ResponseSent;
use picoserve::io::Read;
use picoserve::request::Request;
use picoserve::response::{IntoResponse, Response, ResponseWriter, StatusCode};
use picoserve::routing::RequestHandlerService;

use crate::{display, flash, motor, printer, storage, wifi};

const SECTOR: usize = 4096;

/// Longest wait for the next bytes.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);

/// Longest time for a whole upload.
const UPLOAD_LIMIT: Duration = Duration::from_secs(300);

/// Time between two sectors, in which everything else catches up.
const BREATHE: Duration = Duration::from_millis(5);

/// Time for the answer to go out before the restart.
const ANSWER_TIME: Duration = Duration::from_secs(1);

type Refusal = (StatusCode, &'static str);

const IN_USE: Refusal = (
    StatusCode::CONFLICT,
    "The feeder is in use. Update after the print, or tap Load on the feeder to stop feeding.",
);
const WRONG_FILE: Refusal = (
    StatusCode::BAD_REQUEST,
    "This is not a firmware file for the feeder. Nothing was changed.",
);
const CUT_OFF: Refusal = (
    StatusCode::BAD_REQUEST,
    "The file did not arrive completely. Nothing was changed.",
);
const DAMAGED: Refusal = (
    StatusCode::BAD_REQUEST,
    "The file is damaged. Nothing was changed.",
);
const FLASH_FAILED: Refusal = (
    StatusCode::INTERNAL_SERVER_ERROR,
    "The feeder could not store the file. Nothing was changed.",
);

/// What an update works with. Static, because it is large.
struct Buffers {
    table: [u8; PARTITION_TABLE_MAX_LEN],
    sector: Sector,
}

/// A sector as the flash driver wants it: in RAM and aligned to words.
#[repr(align(4))]
struct Sector([u8; SECTOR]);

static BUFFERS: Mutex<CriticalSectionRawMutex, Buffers> = Mutex::new(Buffers {
    table: [0; PARTITION_TABLE_MAX_LEN],
    sector: Sector([0; SECTOR]),
});

/// Answers an upload of new firmware, and restarts the feeder with it if it is intact.
pub struct Upload;

impl RequestHandlerService for Upload {
    async fn call_request_handler_service<R: Read, W: ResponseWriter<Error = R::Error>>(
        &self,
        (): &(),
        (): (),
        mut request: Request<'_, R>,
        response_writer: W,
    ) -> Result<ResponseSent, W::Error> {
        // Browsers let other websites send this type only after asking, which is never answered.
        let headers = request.parts.headers();
        let from_page = headers
            .get("Content-Type")
            .is_some_and(|kind| kind.as_raw() == b"application/octet-stream");

        let body = request.body_connection.body();
        let length = body.content_length();
        let mut body = body.reader().with_different_timeout(UPLOAD_LIMIT);

        // Held until the restart, so that the motor stays off and nothing else uses flash.
        let in_use = motor::IN_USE.try_lock();
        let result = match &in_use {
            _ if !from_page => Err(WRONG_FILE),
            Err(_) => Err(IN_USE),
            Ok(_) => {
                let _log = storage::LOG.lock().await;
                install(&mut body, length).await
            }
        };
        let (status, text) = match result {
            Ok(()) => (StatusCode::OK, ""),
            Err(refusal) => {
                drop(in_use);
                motor::REDRAW.store(true, Ordering::Relaxed);
                // A browser reads the answer only once it has sent everything.
                let mut rest = [0; 256];
                while let Ok(Ok(1..)) = with_timeout(SILENCE_LIMIT, body.read(&mut rest)).await {}
                let connection = request.body_connection.finalize().await?;
                return Response::new(refusal.0, refusal.1)
                    .write_to(connection, response_writer)
                    .await;
            }
        };
        let connection = request.body_connection.finalize().await?;
        // The new firmware is selected, so it starts even if nobody hears the answer.
        let _ = Response::new(status, text)
            .write_to(connection, response_writer)
            .await;
        Timer::after(ANSWER_TIME).await;
        esp_hal::system::software_reset()
    }
}

/// Writes an image of `length` bytes beside the running firmware, and selects it if it is intact.
async fn install(body: &mut impl Read, length: usize) -> Result<(), Refusal> {
    let mut buffers = BUFFERS.lock().await;
    let Buffers { table, sector } = &mut *buffers;
    let sector = &mut sector.0;
    let mut shown = None;

    for at in (0..length).step_by(SECTOR) {
        let piece = SECTOR.min(length - at);
        sector.fill(0xFF);
        let arrived = with_timeout(SILENCE_LIMIT, body.read_exact(&mut sector[..piece])).await;
        if !matches!(arrived, Ok(Ok(()))) {
            return Err(CUT_OFF);
        }
        write(table, at, &sector[..piece.next_multiple_of(4)], length)?;
        // The motor task, which shows everything else, stands still meanwhile.
        let percent = percent(at + piece, length);
        if shown.replace(percent) != Some(percent) {
            let printer = printer::PRINTER_LINK.lock(Cell::get);
            let link = wifi::LINK.lock(Cell::get);
            display::SHOW.signal(Some((View::Updating { percent }, None, printer, link)));
        }
        Timer::after(BREATHE).await;
    }
    if length == 0 {
        return Err(WRONG_FILE);
    }

    // Read back, so that this also finds what flash did not keep.
    let mut check = Check::new(length);
    for at in (0..length).step_by(SECTOR) {
        let piece = SECTOR.min(length - at);
        let bytes = &mut sector[..piece.next_multiple_of(4)];
        with_updater(table, |updater| {
            let (mut partition, _) = updater.next_partition().map_err(|_| FLASH_FAILED)?;
            partition.read(at as u32, bytes).map_err(|_| FLASH_FAILED)
        })?;
        check.add(&bytes[..piece]);
        Timer::after(BREATHE).await;
    }
    if !check.intact() {
        return Err(DAMAGED);
    }
    with_updater(table, |updater| {
        motor::flash_stall(|| updater.activate_next_partition()).map_err(|_| FLASH_FAILED)
    })
}

/// Erases one sector of the other app partition and writes `bytes` to it.
fn write(
    table: &mut [u8; PARTITION_TABLE_MAX_LEN],
    at: usize,
    bytes: &[u8],
    length: usize,
) -> Result<(), Refusal> {
    with_updater(table, |updater| {
        let (mut partition, _) = updater.next_partition().map_err(|_| FLASH_FAILED)?;
        if at == 0 && !fits(bytes, length, partition.capacity()) {
            return Err(WRONG_FILE);
        }
        // A last sector can be short, but it is erased whole.
        let from = at as u32;
        motor::flash_stall(|| {
            partition
                .erase(from, from + SECTOR as u32)
                .and_then(|()| partition.write(from, bytes))
        })
        .map_err(|_| FLASH_FAILED)
    })
}

fn with_updater(
    table: &mut [u8; PARTITION_TABLE_MAX_LEN],
    action: impl FnOnce(&mut OtaUpdater<'_, '_>) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    flash::with_driver(|driver| {
        let mut updater = OtaUpdater::new(driver, table).map_err(|_| FLASH_FAILED)?;
        action(&mut updater)
    })
    .ok_or(FLASH_FAILED)?
}
