//! Remembers the home network and the settings.

use core::cell::RefCell;
use core::ops::Range;
use core::sync::atomic::Ordering;

use embassy_futures::block_on;
use odoshi::feeder::State;
use odoshi::settings::{ENCODED, Settings};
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

/// The entry of the network.
const NETWORK: u8 = 0;

/// The entry of the settings.
const SETTINGS: u8 = 1;

/// Room for the key and the longest entry, the settings.
const BUFFER: usize = 192;

/// The network was not saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveError;

/// The saved network, or `None` if there is none or it cannot be read.
pub async fn load() -> Option<Network> {
    let mut buffer = [0; BUFFER];
    let mut map = MapStorage::new(REGION, MapConfig::new(RANGE), Cache::new_uncached());
    let entry: &[u8] = map.fetch_item(&mut buffer, &NETWORK).await.ok()??;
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
    map.store_item(&mut buffer, &NETWORK, &entry.as_slice())
        .await
        .map_err(|_| SaveError)
}

/// The saved settings, or the defaults if there are none or they cannot be read.
pub async fn load_settings() -> Settings {
    let mut buffer = [0; BUFFER];
    let mut map = MapStorage::new(REGION, MapConfig::new(RANGE), Cache::new_uncached());
    let entry: Result<Option<&[u8]>, _> = map.fetch_item(&mut buffer, &SETTINGS).await;
    entry
        .ok()
        .flatten()
        .and_then(Settings::decode)
        .unwrap_or_default()
}

/// Why the settings were not saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// The motor is moving filament.
    Moving,
    /// Flash could not be written.
    Failed,
}

/// Saves `settings`. Possible while the motor holds or is off, not while it moves.
pub fn save_settings(settings: &Settings) -> Result<(), SettingsError> {
    let mut entry = [0; ENCODED];
    let length = settings.encode(&mut entry);
    let entry = &entry[..length];

    // The motor task holds this while it moves, and a move that comes due waits for it.
    let _log = storage::LOG.try_lock().map_err(|_| SettingsError::Moving)?;
    let mut buffer = [0; BUFFER];
    let mut map = MapStorage::new(REGION, MapConfig::new(RANGE), Cache::new_uncached());
    // Nothing really waits, because access to flash blocks.
    motor::flash_stall(|| block_on(map.store_item(&mut buffer, &SETTINGS, &entry)))
        .map_err(|_| SettingsError::Failed)
}
