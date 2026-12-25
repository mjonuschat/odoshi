//! The connection to the home network.

use core::fmt::Write;
use core::net::Ipv4Addr;

const FIRST_RETRY_MS: u64 = 5_000;
const LONGEST_RETRY_MS: u64 = 60_000;

/// State of the connection to the home network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// No network is saved.
    None,
    /// Joining for the first time since start-up, or a new network.
    Connecting,
    /// Joined, with this address.
    Online(Ipv4Addr),
    /// Not joined, and trying again.
    Lost,
}

impl Link {
    /// The last line on the display.
    pub fn line(&self) -> heapless::String<15> {
        let mut line = heapless::String::new();
        match self {
            Link::None => line.push_str("No Wi-Fi").map_err(|_| core::fmt::Error),
            Link::Connecting => line.push_str("Connecting").map_err(|_| core::fmt::Error),
            Link::Online(address) => write!(line, "{address}"),
            Link::Lost => line.push_str("Wi-Fi lost").map_err(|_| core::fmt::Error),
        }
        .expect("the longest address has 15 characters");
        line
    }
}

/// Time until the next try after `failures` failed ones in a row.
pub fn retry_after_ms(failures: u32) -> u64 {
    let doublings = failures.saturating_sub(1).min(8);
    (FIRST_RETRY_MS << doublings).min(LONGEST_RETRY_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_names_the_connection() {
        let lines = [
            Link::None,
            Link::Connecting,
            Link::Online(Ipv4Addr::new(255, 255, 255, 255)),
            Link::Lost,
        ]
        .map(|link| link.line());
        assert_eq!(
            lines,
            ["No Wi-Fi", "Connecting", "255.255.255.255", "Wi-Fi lost"]
        );
    }

    #[test]
    fn retries_slow_down_to_once_a_minute() {
        let times = [0, 1, 2, 3, 4, 5, 6, u32::MAX].map(retry_after_ms);
        assert_eq!(
            times,
            [5_000, 5_000, 10_000, 20_000, 40_000, 60_000, 60_000, 60_000]
        );
    }
}
