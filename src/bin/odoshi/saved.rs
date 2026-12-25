//! Remembers the home network.

use core::cell::RefCell;
use core::ops::Range;
use core::sync::atomic::Ordering;

use odoshi::feeder::State;
use odoshi::web::Network;
use sequential_storage::cache::Cache;
use sequential_storage::map::{MapConfig, MapStorage};

use crate::flash::Region;
use crate::{motor, storage};

const SIZE: u32 = 0x4000;

/// Behind the log, in the `spiffs` partition.
// SAFETY: the partition is never mapped.
const REGION: Region = unsafe { Region::new(storage::LOG_END, SIZE) };

const RANGE: Range<u32> = 0..SIZE;

/// The only entry there is.
const KEY: u8 = 0;

/// Room for the key, a length, a name and a password.
const BUFFER: usize = 128;

/// The network was not saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveError;

/// The saved network, or `None` if there is none or it cannot be read.
pub async fn load() -> Option<Network> {
    let mut buffer = [0; BUFFER];
    let mut map = MapStorage::new(REGION, MapConfig::new(RANGE), Cache::new_uncached());
    let entry: &[u8] = map.fetch_item(&mut buffer, &KEY).await.ok()??;
    let (&length, rest) = entry.split_first()?;
    let (name, password) = rest.split_at_checked(usize::from(length))?;
    let text = |bytes| core::str::from_utf8(bytes).ok();
    Network::new(text(name)?, text(password)?).ok()
}

/// Saves `network` in place of an earlier one.
///
/// This can stop everything else for some hundred milliseconds. So it is refused unless the
/// feeder is empty and its motor off.
pub async fn save(network: &Network) -> Result<(), SaveError> {
    let mut entry = heapless::Vec::<u8, 96>::new();
    entry
        .push(network.name().len() as u8)
        .and_then(|()| {
            entry
                .extend_from_slice(network.name().as_bytes())
                .and_then(|()| entry.extend_from_slice(network.password().as_bytes()))
                .map_err(|_| 0)
        })
        .map_err(|_| SaveError)?;

    // The motor cannot start while this is held.
    let _log = storage::LOG.lock().await;
    let empty = motor::STATUS.lock(|status: &RefCell<_>| status.borrow().state == State::Empty);
    if !empty || motor::MOTOR_ON.load(Ordering::Relaxed) {
        return Err(SaveError);
    }
    // Nothing below really waits, because access to flash blocks.
    let mut buffer = [0; BUFFER];
    let mut map = MapStorage::new(REGION, MapConfig::new(RANGE), Cache::new_uncached());
    map.store_item(&mut buffer, &KEY, &entry.as_slice())
        .await
        .map_err(|_| SaveError)
}
