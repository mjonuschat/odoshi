//! The connection to the printer, and what the rest of the firmware knows about it.

use core::cell::{Cell, RefCell};

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use odoshi::settings::{PrinterLink, Settings};

/// The settings as saved.
pub static SETTINGS: Mutex<CriticalSectionRawMutex, RefCell<Option<Settings>>> =
    Mutex::new(RefCell::new(None));

/// Raised when the settings have been saved.
pub static SETTINGS_CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// How the connection to the printer stands.
pub static PRINTER_LINK: Mutex<CriticalSectionRawMutex, Cell<PrinterLink>> =
    Mutex::new(Cell::new(PrinterLink::NotSetUp));

/// The settings, or the defaults while none are saved.
pub fn settings() -> Settings {
    SETTINGS.lock(|settings| settings.borrow().clone().unwrap_or_default())
}

/// Puts `settings` into use.
pub fn use_settings(settings: Settings) {
    SETTINGS.lock(|shared| shared.replace(Some(settings)));
    SETTINGS_CHANGED.signal(());
}
