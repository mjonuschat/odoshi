#![cfg_attr(not(test), no_std)]
//! Firmware logic for the Panda Bamboo Feeder, kept free of hardware access so it is tested on the
//! host.

#[cfg(any(test, feature = "no-feed-test"))]
pub mod bench;
pub mod code;
pub mod draw;
pub mod feeder;
pub mod flash_log;
pub mod hub;
pub mod input;
pub mod link;
pub mod moonraker;
pub mod motion;
pub mod pause;
pub mod report;
pub mod screen;
pub mod settings;
pub mod setup;
pub mod tmc2209;
pub mod update;
pub mod watcher;
pub mod web;
pub mod websocket;

/// First line sent after start-up.
pub const START_LINE: &str = concat!("odoshi ", env!("CARGO_PKG_VERSION"), " wi-fi\r\n");
