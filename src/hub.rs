//! Filament hub reading: millivolt conversion and state bands.

/// What the filament hub reports on its analog line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubState {
    /// No hub on the line.
    Disconnected,
    /// The hub holds no filament.
    Empty,
    /// The hub reports `main`.
    Main,
    /// The hub reports `external`.
    External,
    /// The hub reports `both`.
    Both,
}

impl HubState {
    /// Names the band that `millivolts` falls in.
    pub fn from_millivolts(millivolts: u16) -> HubState {
        match millivolts {
            2701.. => HubState::Disconnected,
            1900..=2700 => HubState::Empty,
            1481..=1899 => HubState::Main,
            1300..=1480 => HubState::External,
            ..=1299 => HubState::Both,
        }
    }

    /// Name used in the serial output.
    pub fn name(self) -> &'static str {
        match self {
            HubState::Disconnected => "disconnected",
            HubState::Empty => "empty",
            HubState::Main => "main",
            HubState::External => "external",
            HubState::Both => "both",
        }
    }
}

/// One reading of the hub's analog line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubReading {
    /// ADC value, where 4095 is full scale.
    pub raw: u16,
}

impl HubReading {
    /// Converts to millivolts as the stock firmware does, with 4095 as 3300 mV.
    pub fn millivolts(self) -> u16 {
        ((u32::from(self.raw) * 3300 + 2047) / 4095) as u16
    }

    /// The band this reading falls in.
    pub fn state(self) -> HubState {
        HubState::from_millivolts(self.millivolts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_match_the_spec_at_every_edge() {
        use HubState::*;
        for (mv, state) in [
            (3300, Disconnected),
            (2701, Disconnected),
            (2700, Empty),
            (1900, Empty),
            (1899, Main),
            (1481, Main),
            (1480, External),
            (1300, External),
            (1299, Both),
            (0, Both),
        ] {
            assert_eq!(HubState::from_millivolts(mv), state, "{mv} mV");
        }
    }

    #[test]
    fn raw_values_convert_on_the_stock_scale() {
        let mv = |raw| HubReading { raw }.millivolts();
        assert_eq!([mv(0), mv(2047), mv(2866), mv(4095)], [0, 1650, 2310, 3300]);
    }
}
