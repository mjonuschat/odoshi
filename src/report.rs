//! Events and their text form on the serial port.

use core::fmt::{self, Display, Formatter, Write};

use crate::hub::HubReading;
use crate::input::{Input, Level};

/// Bytes a serial line can hold, enough for the longest snapshot.
pub const LINE_CAPACITY: usize = 256;

/// One line of serial output.
pub type Line = heapless::String<LINE_CAPACITY>;

/// Something to report, stamped with the time it was detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// Milliseconds since start.
    pub at_ms: u64,
    /// What happened.
    pub kind: EventKind,
}

/// What an [`Event`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// An input settled at a new level.
    Changed(Input, Level),
    /// A new hub reading.
    Hub(HubReading),
    /// The state of every input and the hub.
    Snapshot {
        /// Input levels in the order of [`Input::ALL`].
        levels: [Level; Input::COUNT],
        /// The hub reading.
        hub: HubReading,
    },
}

impl Display for Event {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "[{:>5}.{:03}] ", self.at_ms / 1000, self.at_ms % 1000)?;
        match self.kind {
            EventKind::Changed(input, level) => {
                write!(f, "{} {}", input.name(), level_name(level))?;
                match input.meaning(level) {
                    Some(meaning) => write!(f, " ({meaning})"),
                    None => Ok(()),
                }
            }
            EventKind::Hub(hub) => write!(
                f,
                "hub {}mV raw={} ({})",
                hub.millivolts(),
                hub.raw,
                hub.state().name()
            ),
            EventKind::Snapshot { levels, hub } => {
                f.write_str("snapshot")?;
                for (input, level) in Input::ALL.into_iter().zip(levels) {
                    write!(f, " {}={}", input.name(), level_name(level))?;
                    if let Some(meaning) = input.meaning(level) {
                        write!(f, "({meaning})")?;
                    }
                }
                write!(
                    f,
                    " hub={}mV raw={}({})",
                    hub.millivolts(),
                    hub.raw,
                    hub.state().name()
                )
            }
        }
    }
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Low => "low",
        Level::High => "high",
    }
}

/// The serial line for `event`, ending in `\r\n`.
pub fn format_line(event: &Event) -> Line {
    let mut line = Line::new();
    // Cannot overflow: the longest snapshot fits in `LINE_CAPACITY`, as its test shows.
    let _ = write!(line, "{event}\r\n");
    line
}

/// The serial line saying that `count` events were lost.
pub fn format_dropped(count: u32) -> Line {
    let mut line = Line::new();
    // Cannot overflow: even `u32::MAX` needs far less than `LINE_CAPACITY`.
    let _ = write!(line, "dropped {count} events\r\n");
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: [Level; Input::COUNT] = {
        use Level::*;
        [Low, Low, High, Low, High, High, High, High]
    };

    #[test]
    fn lines_match_the_spec() {
        let line = |at_ms, kind| format_line(&Event { at_ms, kind });
        assert_eq!(
            line(
                110,
                EventKind::Snapshot {
                    levels: IDLE,
                    hub: HubReading { raw: 2866 }
                }
            ),
            "[    0.110] snapshot inlet1=low(empty) inlet2=low(empty) outlet1=high(at rest) \
             outlet2=low(tooth) load=high(released) retract=high(released) gpio3=high gpio13=high \
             hub=2310mV raw=2866(empty)\r\n"
        );
        assert_eq!(
            line(12_345, EventKind::Changed(Input::Inlet1, Level::High)),
            "[   12.345] inlet1 high (filament)\r\n"
        );
        assert_eq!(
            line(5, EventKind::Changed(Input::Gpio3, Level::Low)),
            "[    0.005] gpio3 low\r\n"
        );
        assert_eq!(
            line(13_020, EventKind::Hub(HubReading { raw: 2047 })),
            "[   13.020] hub 1650mV raw=2047 (main)\r\n"
        );
        assert_eq!(format_dropped(3), "dropped 3 events\r\n");
        assert_eq!(
            crate::START_LINE,
            "odoshi 0.1.0 watch-only, motor disabled\r\n"
        );
    }

    #[test]
    fn longest_snapshot_is_not_cut_off() {
        use Level::*;
        let levels = [High, High, High, Low, High, High, High, High];
        let kind = EventKind::Snapshot {
            levels,
            hub: HubReading { raw: 4095 },
        };
        assert_eq!(
            format_line(&Event {
                at_ms: u64::MAX,
                kind
            }),
            "[18446744073709551.615] snapshot inlet1=high(filament) inlet2=high(filament) \
             outlet1=high(at rest) outlet2=low(tooth) load=high(released) retract=high(released) \
             gpio3=high gpio13=high hub=3300mV raw=4095(disconnected)\r\n"
        );
    }
}
