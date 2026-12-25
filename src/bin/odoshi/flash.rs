//! Access to the parts of flash that belong to this firmware.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embedded_storage_async::nor_flash::{
    ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use esp_hal::Blocking;
use esp_hal::flash::{Config, Flash};
use esp_hal::peripherals::FLASH;
use odoshi::flash_log::LogFlash;

/// Words moved at once, from a buffer on the stack.
const CHUNK_WORDS: usize = 64;

/// The driver, or `None` if the chip was not recognised. Nobody holds the lock across a wait.
static DRIVER: Mutex<CriticalSectionRawMutex, Option<Flash<'static, Blocking>>> = Mutex::new(None);

/// Flash could not be read, written or erased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashError;

impl NorFlashError for FlashError {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

/// Sets up flash. Call it once, before anything uses a [`Region`].
pub fn init(flash: FLASH<'static>) {
    if let Ok(driver) = Flash::new(flash, Config::default()) {
        *DRIVER.try_lock().expect("nothing else runs yet") = Some(driver);
    }
}

/// Lets `action` use the driver, or returns `None` if the chip was not recognised.
#[cfg(feature = "remote-flash")]
pub fn with_driver<R>(action: impl FnOnce(&mut Flash<'static, Blocking>) -> R) -> Option<R> {
    let mut driver = DRIVER.try_lock().expect("nobody waits while holding it");
    driver.as_mut().map(action)
}

/// A part of flash that nothing else uses.
#[derive(Debug, Clone, Copy)]
pub struct Region {
    start: u32,
    size: u32,
}

impl Region {
    /// The `size` bytes from `start` on.
    ///
    /// # Safety
    ///
    /// They must not hold code or data that the running firmware maps, such as an app partition.
    pub const unsafe fn new(start: u32, size: u32) -> Region {
        Region { start, size }
    }

    fn address(&self, offset: u32, length: usize) -> Result<u32, FlashError> {
        let end = u32::try_from(length)
            .ok()
            .and_then(|n| offset.checked_add(n));
        end.filter(|&end| end <= self.size)
            .map(|_| self.start + offset)
            .ok_or(FlashError)
    }

    fn with<R>(
        action: impl FnOnce(&mut Flash<'static, Blocking>) -> Result<R, esp_hal::flash::Error>,
    ) -> Result<R, FlashError> {
        let mut driver = DRIVER.try_lock().expect("nobody waits while holding it");
        action(driver.as_mut().ok_or(FlashError)?).map_err(|_| FlashError)
    }

    fn read_bytes(&self, offset: u32, bytes: &mut [u8]) -> Result<(), FlashError> {
        let mut address = self.address(offset, bytes.len())?;
        // The driver takes words in RAM only.
        let mut words = [0; CHUNK_WORDS];
        for chunk in bytes.chunks_mut(CHUNK_WORDS * 4) {
            let words = &mut words[..chunk.len() / 4];
            Region::with(|driver| driver.read(address, words))?;
            for (bytes, word) in chunk.as_chunks_mut().0.iter_mut().zip(words) {
                *bytes = word.to_ne_bytes();
            }
            address += chunk.len() as u32;
        }
        Ok(())
    }

    fn write_bytes(&self, offset: u32, bytes: &[u8]) -> Result<(), FlashError> {
        let mut address = self.address(offset, bytes.len())?;
        let mut words = [0; CHUNK_WORDS];
        for chunk in bytes.chunks(CHUNK_WORDS * 4) {
            let words = &mut words[..chunk.len() / 4];
            for (word, bytes) in words.iter_mut().zip(chunk.as_chunks().0) {
                *word = u32::from_ne_bytes(*bytes);
            }
            // SAFETY: `new` requires that nothing in the region is mapped, and `address` has
            // checked that the range lies in it.
            Region::with(|driver| unsafe { driver.write(address, words) })?;
            address += chunk.len() as u32;
        }
        Ok(())
    }
}

impl LogFlash for Region {
    type Error = FlashError;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), FlashError> {
        self.read_bytes(offset, bytes)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), FlashError> {
        self.write_bytes(offset, bytes)
    }
}

impl ErrorType for Region {
    type Error = FlashError;
}

impl ReadNorFlash for Region {
    const READ_SIZE: usize = 4;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), FlashError> {
        self.read_bytes(offset, bytes)
    }

    fn capacity(&self) -> usize {
        self.size as usize
    }
}

impl NorFlash for Region {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), FlashError> {
        let length = to.checked_sub(from).ok_or(FlashError)?;
        let address = self.address(from, length as usize)?;
        // SAFETY: as for writing.
        Region::with(|driver| unsafe { driver.erase(address, address + length) })
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), FlashError> {
        self.write_bytes(offset, bytes)
    }
}
