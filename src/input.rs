//! Sensor and button inputs and their debouncing.

/// Electrical level of an input pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// The pin reads low.
    Low,
    /// The pin reads high.
    High,
}

impl Level {
    /// Converts a pin reading, where `true` means high.
    pub fn from_is_high(is_high: bool) -> Level {
        if is_high { Level::High } else { Level::Low }
    }
}

/// A digital input of the feeder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// First inlet filament sensor, GPIO14.
    Inlet1,
    /// Second inlet filament sensor, GPIO21.
    Inlet2,
    /// First outlet sensor, GPIO47: whether the buffer is at rest.
    Outlet1,
    /// Second outlet sensor, GPIO48: a toothed track that alternates as the buffer moves.
    Outlet2,
    /// Load button, GPIO5.
    Load,
    /// Retract button, GPIO2.
    Retract,
    /// GPIO3, whose function is unknown.
    Gpio3,
    /// GPIO13, whose function is unknown.
    Gpio13,
}

impl Input {
    /// Number of inputs.
    pub const COUNT: usize = 8;

    /// Every input, in reporting order.
    pub const ALL: [Input; Input::COUNT] = [
        Input::Inlet1,
        Input::Inlet2,
        Input::Outlet1,
        Input::Outlet2,
        Input::Load,
        Input::Retract,
        Input::Gpio3,
        Input::Gpio13,
    ];

    /// Name used in the serial output.
    pub fn name(self) -> &'static str {
        match self {
            Input::Inlet1 => "inlet1",
            Input::Inlet2 => "inlet2",
            Input::Outlet1 => "outlet1",
            Input::Outlet2 => "outlet2",
            Input::Load => "load",
            Input::Retract => "retract",
            Input::Gpio3 => "gpio3",
            Input::Gpio13 => "gpio13",
        }
    }

    /// What `level` says about the hardware, or `None` if the input's function is unknown.
    pub fn meaning(self, level: Level) -> Option<&'static str> {
        let (high, low) = match self {
            Input::Inlet1 | Input::Inlet2 => ("filament", "empty"),
            Input::Outlet1 => ("at rest", "moved"),
            Input::Outlet2 => ("gap", "tooth"),
            Input::Load | Input::Retract => ("released", "pressed"),
            Input::Gpio3 | Input::Gpio13 => return None,
        };
        Some(match level {
            Level::High => high,
            Level::Low => low,
        })
    }

    /// Milliseconds a new level must hold before it is accepted.
    pub fn hold_ms(self) -> u64 {
        if self.is_button() { 30 } else { 5 }
    }

    /// Whether this input is a push button.
    pub fn is_button(self) -> bool {
        matches!(self, Input::Load | Input::Retract)
    }
}

/// Accepts a level change only after the new level has held for a set time.
#[derive(Debug, Clone)]
pub struct Debouncer {
    level: Level,
    hold_ms: u64,
    changed_since_ms: Option<u64>,
}

impl Debouncer {
    /// Starts at `initial`, requiring new levels to hold for `hold_ms`.
    pub fn new(initial: Level, hold_ms: u64) -> Self {
        Self {
            level: initial,
            hold_ms,
            changed_since_ms: None,
        }
    }

    /// Feeds one sample taken at `now_ms` and returns the new level when a change is accepted.
    pub fn update(&mut self, now_ms: u64, sample: Level) -> Option<Level> {
        if sample == self.level {
            self.changed_since_ms = None;
            return None;
        }
        let since_ms = *self.changed_since_ms.get_or_insert(now_ms);
        if now_ms - since_ms < self.hold_ms {
            return None;
        }
        self.level = sample;
        self.changed_since_ms = None;
        Some(sample)
    }

    /// The last accepted level.
    pub fn level(&self) -> Level {
        self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_reading_maps_to_level() {
        assert_eq!(Level::from_is_high(true), Level::High);
        assert_eq!(Level::from_is_high(false), Level::Low);
    }

    #[test]
    fn change_is_reported_once_after_the_hold_time() {
        let mut d = Debouncer::new(Level::Low, 5);
        for t in 10..15 {
            assert_eq!(d.update(t, Level::High), None);
        }
        assert_eq!(d.update(15, Level::High), Some(Level::High));
        assert_eq!(d.update(16, Level::High), None);
        assert_eq!(d.level(), Level::High);
    }

    #[test]
    fn glitch_restarts_the_hold_time() {
        let mut d = Debouncer::new(Level::Low, 5);
        assert_eq!(d.update(10, Level::High), None);
        assert_eq!(d.update(14, Level::Low), None);
        assert_eq!(d.update(15, Level::High), None);
        assert_eq!(d.update(19, Level::High), None);
        assert_eq!(d.update(20, Level::High), Some(Level::High));
    }

    #[test]
    fn meanings_and_hold_times_match_the_spec() {
        let row = |i: Input| {
            (
                i.name(),
                i.meaning(Level::High),
                i.meaning(Level::Low),
                i.hold_ms(),
            )
        };
        assert_eq!(
            Input::ALL.map(row),
            [
                ("inlet1", Some("filament"), Some("empty"), 5),
                ("inlet2", Some("filament"), Some("empty"), 5),
                ("outlet1", Some("at rest"), Some("moved"), 5),
                ("outlet2", Some("gap"), Some("tooth"), 5),
                ("load", Some("released"), Some("pressed"), 30),
                ("retract", Some("released"), Some("pressed"), 30),
                ("gpio3", None, None, 5),
                ("gpio13", None, None, 5),
            ]
        );
    }
}
