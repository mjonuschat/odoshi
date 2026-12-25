//! Input samples, steps and distances, and what a powered motor needs to go on.

use crate::input::{Input, Level};

/// Time between two step pulses, which gives 20 mm/s.
pub const STEP_PERIOD_US: u16 = 194;

/// 200 full steps of 32 microsteps each.
const STEPS_PER_TURN: u32 = 6_400;

/// Filament moved per motor turn in micrometres, the value the stock firmware uses.
const UM_PER_TURN: u32 = 24_810;

/// Steps sent in one burst.
pub const BURST_STEPS: u16 = 50;

/// Oldest input sample that may be trusted while the motor is powered.
///
/// The motor moves filament by at most 2 mm in this time, and the buffer keeps room for more. A
/// tighter limit would end a print over a hiccup that does no harm.
const MAX_SAMPLE_AGE_US: u64 = 100_000;

/// Oldest motor progress that still lets the watchdog be fed while the motor is on.
const MAX_PROGRESS_AGE_MS: u32 = 500;

/// The inputs as last sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputSample {
    /// When the pins were read.
    pub sampled_us: u64,
    /// When the latest debounced change was accepted.
    pub changed_us: u64,
    /// Debounced levels, indexed by [`Input`].
    pub settled: [Level; Input::COUNT],
}

/// Why the motor cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveError {
    /// The driver did not reply.
    NotAnswering,
    /// The driver that replied is not a TMC2209.
    WrongDriver,
    /// The driver did not accept every setting.
    SettingsNotAccepted,
    /// The driver was reset, so its settings are lost.
    Restarted,
    /// The driver reports an error.
    Fault,
    /// The input samples are too old to show whether the motor may stay on.
    StaleInputs,
}

/// Whether `sample` is recent enough at `now_us` to be trusted while the motor is powered.
///
/// Writing to flash stops everything, sampling included. So the age counts from the end of the last
/// write if that is later, and `stalled_until_us` is `u64::MAX` while one is under way.
pub fn inputs_fresh(now_us: u64, sample: &InputSample, stalled_until_us: u64) -> bool {
    let since = sample.sampled_us.max(stalled_until_us);
    // Saturating: the sample can be taken just after `now_us` was read.
    now_us.saturating_sub(since) <= MAX_SAMPLE_AGE_US
}

/// Distance that `steps` cover, rounded to tenths of a millimetre.
pub fn tenths_of_mm(steps: u64) -> u64 {
    const UM_PER_TENTH: u64 = 100;
    const DIVISOR: u64 = STEPS_PER_TURN as u64 * UM_PER_TENTH;
    (steps * u64::from(UM_PER_TURN) + DIVISOR / 2) / DIVISOR
}

/// Whole steps that fit into `mm` millimetres.
pub const fn steps_for_mm(mm: u32) -> u32 {
    (mm as u64 * 1_000 * STEPS_PER_TURN as u64 / UM_PER_TURN as u64) as u32
}

/// Whether the watchdog may be fed: a powered motor must have made progress recently.
///
/// Both times are in milliseconds and may wrap around.
pub fn watchdog_may_feed(now_ms: u32, motor_on: bool, progress_ms: u32) -> bool {
    !motor_on || now_ms.wrapping_sub(progress_ms) <= MAX_PROGRESS_AGE_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_fresh_for_a_tenth_of_a_second() {
        let sample = InputSample {
            sampled_us: 1_000_000,
            changed_us: 0,
            settled: [Level::High; Input::COUNT],
        };
        assert!(inputs_fresh(1_100_000, &sample, 0));
        assert!(!inputs_fresh(1_100_001, &sample, 0));
        assert!(inputs_fresh(999_999, &sample, 0));
    }

    #[test]
    fn a_flash_stall_does_not_count() {
        let sample = InputSample {
            sampled_us: 1_000_000,
            changed_us: 0,
            settled: [Level::High; Input::COUNT],
        };
        // While flash is being written, and just after 400 ms of it.
        assert!(inputs_fresh(9_000_000, &sample, u64::MAX));
        assert!(inputs_fresh(1_400_000, &sample, 1_400_000));
        assert!(inputs_fresh(1_500_000, &sample, 1_400_000));
        assert!(!inputs_fresh(1_500_001, &sample, 1_400_000));
    }

    #[test]
    fn watchdog_depends_on_motor_progress_only_while_the_motor_is_on() {
        assert!(watchdog_may_feed(10_000, false, 0));
        assert!(watchdog_may_feed(10_000, true, 9_500));
        assert!(!watchdog_may_feed(10_000, true, 9_499));
    }

    #[test]
    fn watchdog_judges_progress_across_a_clock_wrap() {
        assert!(watchdog_may_feed(200, true, u32::MAX - 100));
        assert!(!watchdog_may_feed(500, true, u32::MAX - 100));
    }

    #[test]
    fn distances_do_not_overflow() {
        assert_eq!(
            [10, 30, 50, 60, 2_000, 2_500].map(steps_for_mm),
            [2_579, 7_738, 12_898, 15_477, 515_920, 644_901]
        );
        assert_eq!(
            [0, 50, 6_036, 12_898, 173_346, 644_901, 85_000_000].map(tenths_of_mm),
            [0, 2, 234, 500, 6_720, 25_000, 3_295_078]
        );
    }
}
