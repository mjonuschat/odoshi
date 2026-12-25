#![cfg_attr(not(test), no_std)]
//! Firmware logic for the Panda Bamboo Feeder, kept free of hardware access so it is tested on the
//! host.

pub mod draw;
pub mod feeder;
pub mod flash_log;
pub mod hub;
pub mod input;
pub mod motion;
pub mod report;
pub mod screen;
pub mod tmc2209;
pub mod watcher;

/// First line sent after start-up.
pub const START_LINE: &str = concat!(
    "odoshi ",
    env!("CARGO_PKG_VERSION"),
    " automatic feeding\r\n"
);
