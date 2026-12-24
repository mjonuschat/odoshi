//! Events and their text form on the serial port.

use core::fmt::{self, Display, Formatter, Write};

use crate::feeder::{Note, Problem, State};
use crate::hub::HubReading;
use crate::input::{Input, Level};
use crate::motion::{Direction, MoveError, StopReason, tenths_of_mm};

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
    /// The firmware started.
    Started(RestartReason),
    /// The motor driver was asked whether it answers.
    DriverCheck {
        /// Whether it replied.
        answers: bool,
    },
    /// The hub reading after it has had time to settle.
    HubSettled(HubReading),
    /// A move began.
    MoveStarted(Direction),
    /// A move was stopped.
    MoveStopped {
        /// Steps taken.
        steps: u32,
        /// Why it stopped.
        reason: StopReason,
        /// Time it took to switch the motor off, when a stop had to be timed.
        off_after_us: Option<u32>,
    },
    /// A move failed.
    MoveFailed {
        /// Steps taken.
        steps: u32,
        /// What went wrong.
        error: MoveError,
    },
    /// Something the feeder did on its own.
    Feeder(Note),
    /// How long it took to switch the motor off.
    MotorOff {
        /// Microseconds it took.
        after_us: u32,
    },
}

/// Why the firmware started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartReason {
    /// Power was applied.
    PowerOn,
    /// A watchdog reset the chip.
    Watchdog,
    /// The firmware panicked.
    Panic,
    /// Any other reset.
    Other,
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
            EventKind::Started(reason) => {
                write!(f, "started by {}", restart_reason_name(reason))
            }
            EventKind::DriverCheck { answers: true } => f.write_str("driver answers"),
            EventKind::DriverCheck { answers: false } => f.write_str("driver not answering"),
            EventKind::HubSettled(hub) => write!(
                f,
                "hub settled {}mV raw={} ({})",
                hub.millivolts(),
                hub.raw,
                hub.state().name()
            ),
            EventKind::MoveStarted(Direction::Feed) => f.write_str("move feed"),
            EventKind::MoveStarted(Direction::Retract) => f.write_str("move retract"),
            EventKind::MoveStopped {
                steps,
                reason,
                off_after_us,
            } => {
                f.write_str("move stopped ")?;
                write_travel(f, steps)?;
                write!(f, " ({})", stop_reason_name(reason))?;
                match off_after_us {
                    Some(us) => {
                        f.write_str(", ")?;
                        write_motor_off(f, us)
                    }
                    None => Ok(()),
                }
            }
            EventKind::MoveFailed { steps, error } => {
                f.write_str("move failed ")?;
                write_travel(f, steps)?;
                write!(f, " ({})", move_error_name(error))
            }
            EventKind::Feeder(note) => write_note(f, note),
            EventKind::MotorOff { after_us } => write_motor_off(f, after_us),
        }
    }
}

fn write_travel(f: &mut Formatter<'_>, steps: u32) -> fmt::Result {
    let tenths = tenths_of_mm(u64::from(steps));
    write!(f, "after {}.{} mm, {steps} steps", tenths / 10, tenths % 10)
}

fn write_motor_off(f: &mut Formatter<'_>, after_us: u32) -> fmt::Result {
    let tenths_of_ms = (after_us + 50) / 100;
    write!(
        f,
        "motor off after {}.{} ms",
        tenths_of_ms / 10,
        tenths_of_ms % 10
    )
}

fn write_note(f: &mut Formatter<'_>, note: Note) -> fmt::Result {
    match note {
        Note::Entered(state) => write!(f, "state {}", state_name(state)),
        Note::GaveUp(problem) => write!(f, "gave up: {}", problem_name(problem)),
        Note::SpoolEmpty => f.write_str("spool empty"),
        Note::HeldByPrinter => f.write_str("filament held by the printer"),
        Note::LoadIgnored => f.write_str("load ignored, buffer not at rest"),
        Note::Fed { steps, refills } => {
            let tenths = tenths_of_mm(steps);
            write!(
                f,
                "fed {}.{} mm, {refills} refills",
                tenths / 10,
                tenths % 10
            )
        }
    }
}

fn state_name(state: State) -> &'static str {
    match state {
        State::Empty => "empty",
        State::Parking => "parking",
        State::Ready => "ready",
        State::Loading => "loading",
        State::Automatic => "automatic",
        State::Unloading => "unloading",
    }
}

fn problem_name(problem: Problem) -> &'static str {
    match problem {
        Problem::NotGripped => "filament not gripped",
        Problem::ExtruderNotReached => "extruder not reached",
        Problem::NotFilling => "buffer not filling",
        Problem::NotHolding => "buffer not holding",
        Problem::BufferStuck => "buffer stuck",
        Problem::NotEjected => "filament not ejected",
        Problem::Motor(error) => move_error_name(error),
    }
}

fn restart_reason_name(reason: RestartReason) -> &'static str {
    match reason {
        RestartReason::PowerOn => "power on",
        RestartReason::Watchdog => "watchdog",
        RestartReason::Panic => "panic",
        RestartReason::Other => "other",
    }
}

fn stop_reason_name(reason: StopReason) -> &'static str {
    match reason {
        StopReason::Released => "released",
        StopReason::ReleasedEarly => "released before first step",
        StopReason::Limit => "limit",
        StopReason::OtherButton => "other button",
        StopReason::BufferMoved => "buffer moved",
    }
}

fn move_error_name(error: MoveError) -> &'static str {
    match error {
        MoveError::NotAnswering => "driver not answering",
        MoveError::WrongDriver => "wrong driver",
        MoveError::SettingsNotAccepted => "driver settings not accepted",
        MoveError::Restarted => "driver restarted",
        MoveError::Fault => "driver fault",
        MoveError::StaleInputs => "inputs stale",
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
        assert_eq!(crate::START_LINE, "odoshi 0.3.0 automatic feeding\r\n");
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

    #[test]
    fn motor_lines_match_the_spec() {
        use EventKind::*;
        let line = |kind| {
            format_line(&Event {
                at_ms: 12_345,
                kind,
            })
        };
        let hub = HubReading { raw: 1762 };
        for (kind, text) in [
            (Started(RestartReason::PowerOn), "started by power on"),
            (Started(RestartReason::Watchdog), "started by watchdog"),
            (Started(RestartReason::Panic), "started by panic"),
            (Started(RestartReason::Other), "started by other"),
            (DriverCheck { answers: true }, "driver answers"),
            (DriverCheck { answers: false }, "driver not answering"),
            (HubSettled(hub), "hub settled 1420mV raw=1762 (external)"),
            (MoveStarted(Direction::Feed), "move feed"),
            (MoveStarted(Direction::Retract), "move retract"),
            (
                stopped(12_898, StopReason::Limit, None),
                "move stopped after 50.0 mm, 12898 steps (limit)",
            ),
            (
                stopped(6036, StopReason::Released, Some(4_249)),
                "move stopped after 23.4 mm, 6036 steps (released), motor off after 4.2 ms",
            ),
            (
                stopped(50, StopReason::OtherButton, Some(960)),
                "move stopped after 0.2 mm, 50 steps (other button), motor off after 1.0 ms",
            ),
            (
                stopped(0, StopReason::ReleasedEarly, None),
                "move stopped after 0.0 mm, 0 steps (released before first step)",
            ),
            (
                stopped(0, StopReason::BufferMoved, None),
                "move stopped after 0.0 mm, 0 steps (buffer moved)",
            ),
            (
                failed(MoveError::NotAnswering),
                "move failed after 0.0 mm, 0 steps (driver not answering)",
            ),
            (
                failed(MoveError::WrongDriver),
                "move failed after 0.0 mm, 0 steps (wrong driver)",
            ),
            (
                failed(MoveError::SettingsNotAccepted),
                "move failed after 0.0 mm, 0 steps (driver settings not accepted)",
            ),
            (
                failed(MoveError::Restarted),
                "move failed after 0.0 mm, 0 steps (driver restarted)",
            ),
            (
                failed(MoveError::Fault),
                "move failed after 0.0 mm, 0 steps (driver fault)",
            ),
            (
                failed(MoveError::StaleInputs),
                "move failed after 0.0 mm, 0 steps (inputs stale)",
            ),
        ] {
            assert_eq!(line(kind), format!("[   12.345] {text}\r\n").as_str());
        }
    }

    #[test]
    fn feeder_lines_match_the_spec() {
        use EventKind::{Feeder, MotorOff};
        use Note::*;
        let line = |kind| {
            format_line(&Event {
                at_ms: 12_345,
                kind,
            })
        };
        let motor = |error| Feeder(GaveUp(Problem::Motor(error)));
        for (kind, text) in [
            (Feeder(Entered(State::Empty)), "state empty"),
            (Feeder(Entered(State::Parking)), "state parking"),
            (Feeder(Entered(State::Ready)), "state ready"),
            (Feeder(Entered(State::Loading)), "state loading"),
            (Feeder(Entered(State::Automatic)), "state automatic"),
            (Feeder(Entered(State::Unloading)), "state unloading"),
            (
                Feeder(GaveUp(Problem::NotGripped)),
                "gave up: filament not gripped",
            ),
            (
                Feeder(GaveUp(Problem::ExtruderNotReached)),
                "gave up: extruder not reached",
            ),
            (
                Feeder(GaveUp(Problem::NotFilling)),
                "gave up: buffer not filling",
            ),
            (
                Feeder(GaveUp(Problem::NotHolding)),
                "gave up: buffer not holding",
            ),
            (
                Feeder(GaveUp(Problem::BufferStuck)),
                "gave up: buffer stuck",
            ),
            (
                Feeder(GaveUp(Problem::NotEjected)),
                "gave up: filament not ejected",
            ),
            (
                motor(MoveError::NotAnswering),
                "gave up: driver not answering",
            ),
            (motor(MoveError::WrongDriver), "gave up: wrong driver"),
            (
                motor(MoveError::SettingsNotAccepted),
                "gave up: driver settings not accepted",
            ),
            (motor(MoveError::Restarted), "gave up: driver restarted"),
            (motor(MoveError::Fault), "gave up: driver fault"),
            (motor(MoveError::StaleInputs), "gave up: inputs stale"),
            (Feeder(SpoolEmpty), "spool empty"),
            (Feeder(HeldByPrinter), "filament held by the printer"),
            (Feeder(LoadIgnored), "load ignored, buffer not at rest"),
            (
                Feeder(Fed {
                    steps: 85_000_000,
                    refills: 34_321,
                }),
                "fed 329507.8 mm, 34321 refills",
            ),
            (MotorOff { after_us: 849 }, "motor off after 0.8 ms"),
        ] {
            assert_eq!(line(kind), format!("[   12.345] {text}\r\n").as_str());
        }
    }

    fn stopped(steps: u32, reason: StopReason, off_after_us: Option<u32>) -> EventKind {
        EventKind::MoveStopped {
            steps,
            reason,
            off_after_us,
        }
    }

    fn failed(error: MoveError) -> EventKind {
        EventKind::MoveFailed { steps: 0, error }
    }
}
