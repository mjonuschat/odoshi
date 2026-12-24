//! When a motor move starts, stops and fails, and how far it has gone.

use crate::input::{Input, Level};

/// Time between two step pulses, which gives 20 mm/s.
pub const STEP_PERIOD_US: u16 = 194;

/// 200 full steps of 32 microsteps each.
const STEPS_PER_TURN: u32 = 6_400;

/// Filament moved per motor turn in micrometres, the value the stock firmware uses.
const UM_PER_TURN: u32 = 24_810;

/// Steps in one button press: 50 mm.
pub const STEPS_PER_PRESS: u32 = 50_000 * STEPS_PER_TURN / UM_PER_TURN;

/// Most steps sent in one burst.
pub const BURST_STEPS: u16 = 50;

/// Oldest input sample that may be trusted while the motor is powered.
const MAX_SAMPLE_AGE_US: u64 = 10_000;

/// Oldest motor progress that still lets the watchdog be fed while the motor is on.
const MAX_PROGRESS_AGE_MS: u32 = 500;

/// Which way a move takes the filament.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Toward the printer, started by the load button.
    Feed,
    /// Back from the printer, started by the retract button.
    Retract,
}

impl Direction {
    /// The button that starts this move and the other one.
    fn buttons(self) -> (Input, Input) {
        match self {
            Direction::Feed => (Input::Load, Input::Retract),
            Direction::Retract => (Input::Retract, Input::Load),
        }
    }
}

/// The inputs as last sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputSample {
    /// When the pins were read.
    pub sampled_us: u64,
    /// When the latest debounced change was accepted.
    pub changed_us: u64,
    /// Levels as read, indexed by [`Input`].
    pub raw: [Level; Input::COUNT],
    /// Debounced levels, indexed by [`Input`].
    pub settled: [Level; Input::COUNT],
}

/// Why a move ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The button was released.
    Released,
    /// The button was released before the first step was sent.
    ReleasedEarly,
    /// The distance for one press was reached.
    Limit,
    /// The other button was pressed.
    OtherButton,
    /// The buffer left its rest position while feeding.
    BufferMoved,
}

/// Why a move failed.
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
    /// The input samples are too old to show whether the move should stop.
    StaleInputs,
}

/// How a move ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The move was stopped.
    Stopped(StopReason),
    /// The move failed.
    Failed(MoveError),
}

/// How far a move has got, which decides what can end it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The motor is still off.
    Preparing,
    /// The motor is on.
    Powered,
    /// The motor is on and the first burst is about to be sent.
    FirstBurst,
}

/// Whether a move in `direction` may go on at `now_us`, and if not, how it ends.
pub fn check(
    direction: Direction,
    phase: Phase,
    now_us: u64,
    sample: &InputSample,
) -> Result<(), End> {
    // Saturating: the sample can be taken just after `now_us` was read.
    let age_us = now_us.saturating_sub(sample.sampled_us);
    if phase != Phase::Preparing && age_us > MAX_SAMPLE_AGE_US {
        return Err(End::Failed(MoveError::StaleInputs));
    }

    let (own, other) = direction.buttons();
    let settled = |input: Input| sample.settled[input as usize];
    let reason = if settled(other) == Level::Low {
        StopReason::OtherButton
    } else if settled(own) == Level::High {
        StopReason::Released
    } else if direction == Direction::Feed && settled(Input::Outlet1) == Level::Low {
        StopReason::BufferMoved
    } else if phase == Phase::FirstBurst && sample.raw[own as usize] == Level::High {
        StopReason::ReleasedEarly
    } else {
        return Ok(());
    };
    Err(End::Stopped(reason))
}

/// What a button press asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Start a move.
    Start(Direction),
    /// Load was pressed while the buffer is away from rest, so nothing moves.
    Blocked,
}

/// Turns button presses into requests, one per press.
#[derive(Debug, Clone, Default)]
pub struct Trigger {
    armed: bool,
}

impl Trigger {
    /// Not armed: both buttons must be seen released before a press counts.
    pub fn new() -> Trigger {
        Trigger::default()
    }

    /// Returns the request made by the press that `sample` shows, if any.
    pub fn poll(&mut self, sample: &InputSample) -> Option<Request> {
        let pressed = |input: Input| sample.settled[input as usize] == Level::Low;
        let (load, retract) = (pressed(Input::Load), pressed(Input::Retract));
        if !load && !retract {
            self.armed = true;
            return None;
        }
        if !self.armed {
            return None;
        }
        self.armed = false;
        match (load, retract) {
            (true, true) => None,
            (true, false) if sample.settled[Input::Outlet1 as usize] == Level::Low => {
                Some(Request::Blocked)
            }
            (true, false) => Some(Request::Start(Direction::Feed)),
            _ => Some(Request::Start(Direction::Retract)),
        }
    }
}

/// Counts the steps of one move.
#[derive(Debug, Clone, Default)]
pub struct Travel {
    steps: u32,
    burst: u16,
}

impl Travel {
    /// No steps taken yet.
    pub fn new() -> Travel {
        Travel::default()
    }

    /// Length of the next burst, counted as taken, or `None` when the press has gone its distance.
    pub fn next_burst(&mut self) -> Option<u16> {
        let burst = (STEPS_PER_PRESS - self.steps).min(u32::from(BURST_STEPS)) as u16;
        if burst == 0 {
            return None;
        }
        self.burst = burst;
        self.steps += u32::from(burst);
        Some(burst)
    }

    /// Corrects the count when the latest burst was interrupted `elapsed_us` after it began.
    pub fn cut_burst(&mut self, elapsed_us: u64) {
        // The first step begins at once, hence one more than the whole periods.
        let begun = elapsed_us / u64::from(STEP_PERIOD_US) + 1;
        let kept = begun.min(u64::from(self.burst)) as u16;
        self.steps -= u32::from(self.burst - kept);
        self.burst = kept;
    }

    /// Steps taken so far.
    pub fn steps(&self) -> u32 {
        self.steps
    }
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
    use Level::{High, Low};

    const NOW: u64 = 1_000_000;

    /// Idle: no filament, buffer at rest, both buttons released; sampled at [`NOW`].
    fn sample(changes: &[(Input, Level)]) -> InputSample {
        let mut levels = [Low, Low, High, Low, High, High, High, High];
        for (input, level) in changes {
            levels[*input as usize] = *level;
        }
        InputSample {
            sampled_us: NOW,
            changed_us: 0,
            raw: levels,
            settled: levels,
        }
    }

    #[test]
    fn trigger_needs_a_release_first() {
        let load = sample(&[(Input::Load, Low)]);
        let mut t = Trigger::new();
        assert_eq!(t.poll(&load), None);
        assert_eq!(t.poll(&sample(&[])), None);
        assert_eq!(t.poll(&load), Some(Request::Start(Direction::Feed)));
        assert_eq!(t.poll(&load), None);
        assert_eq!(t.poll(&sample(&[])), None);
        assert_eq!(
            t.poll(&sample(&[(Input::Retract, Low)])),
            Some(Request::Start(Direction::Retract))
        );
    }

    #[test]
    fn both_buttons_start_nothing_until_both_are_released() {
        let mut t = Trigger::new();
        t.poll(&sample(&[]));
        assert_eq!(
            t.poll(&sample(&[(Input::Load, Low), (Input::Retract, Low)])),
            None
        );
        assert_eq!(t.poll(&sample(&[(Input::Load, Low)])), None);
        t.poll(&sample(&[]));
        assert!(t.poll(&sample(&[(Input::Load, Low)])).is_some());
    }

    #[test]
    fn load_is_blocked_while_the_buffer_is_away_from_rest() {
        let mut t = Trigger::new();
        t.poll(&sample(&[]));
        let moved = [(Input::Outlet1, Low), (Input::Load, Low)];
        assert_eq!(t.poll(&sample(&moved)), Some(Request::Blocked));
        t.poll(&sample(&[]));
        let moved = [(Input::Outlet1, Low), (Input::Retract, Low)];
        assert_eq!(
            t.poll(&sample(&moved)),
            Some(Request::Start(Direction::Retract))
        );
    }

    #[test]
    fn stop_conditions_hold_in_every_phase() {
        use Direction::*;
        let stop = |reason| Err(End::Stopped(reason));
        for phase in [Phase::Preparing, Phase::Powered, Phase::FirstBurst] {
            let c = |d, changes: &[(Input, Level)]| check(d, phase, NOW, &sample(changes));
            assert_eq!(c(Feed, &[(Input::Load, Low)]), Ok(()));
            assert_eq!(c(Feed, &[]), stop(StopReason::Released));
            assert_eq!(
                c(Feed, &[(Input::Load, Low), (Input::Retract, Low)]),
                stop(StopReason::OtherButton)
            );
            assert_eq!(
                c(Feed, &[(Input::Retract, Low)]),
                stop(StopReason::OtherButton)
            );
            assert_eq!(
                c(Feed, &[(Input::Load, Low), (Input::Outlet1, Low)]),
                stop(StopReason::BufferMoved)
            );
            assert_eq!(
                c(Retract, &[(Input::Retract, Low), (Input::Outlet1, Low)]),
                Ok(())
            );
        }
    }

    #[test]
    fn release_not_yet_debounced_prevents_the_first_burst() {
        for (direction, button) in [
            (Direction::Feed, Input::Load),
            (Direction::Retract, Input::Retract),
        ] {
            let mut s = sample(&[(button, Low)]);
            s.raw[button as usize] = High;
            assert_eq!(check(direction, Phase::Powered, NOW, &s), Ok(()));
            assert_eq!(
                check(direction, Phase::FirstBurst, NOW, &s),
                Err(End::Stopped(StopReason::ReleasedEarly))
            );
        }
    }

    #[test]
    fn stale_samples_fail_only_while_powered() {
        let s = sample(&[(Input::Load, Low)]);
        let stale = Err(End::Failed(MoveError::StaleInputs));
        assert_eq!(
            check(Direction::Feed, Phase::Powered, NOW + 10_000, &s),
            Ok(())
        );
        assert_eq!(
            check(Direction::Feed, Phase::Powered, NOW + 10_001, &s),
            stale
        );
        assert_eq!(
            check(Direction::Feed, Phase::FirstBurst, NOW + 10_001, &s),
            stale
        );
        let released = sample(&[]);
        assert_eq!(
            check(Direction::Feed, Phase::Powered, NOW + 10_001, &released),
            stale
        );
        assert_eq!(
            check(Direction::Feed, Phase::Preparing, NOW + 10_001, &s),
            Ok(())
        );
    }

    #[test]
    fn a_press_travels_exactly_fifty_millimetres() {
        let mut travel = Travel::new();
        let bursts: Vec<u16> = std::iter::from_fn(|| travel.next_burst()).collect();
        assert_eq!((bursts.len(), bursts[257]), (258, 48));
        assert!(bursts.iter().all(|&steps| steps <= BURST_STEPS));
        assert_eq!(travel.steps(), 12_898);
        assert_eq!([0, 50, 6036, 12_898].map(tenths_of_mm), [0, 2, 234, 500]);
    }

    #[test]
    fn an_interrupted_burst_counts_only_the_steps_begun() {
        let after = |elapsed_us| {
            let mut travel = Travel::new();
            travel.next_burst();
            travel.next_burst();
            travel.cut_burst(elapsed_us);
            travel.steps()
        };
        assert_eq!(
            [0, 193, 194, 9_699, 20_000].map(after),
            [51, 51, 52, 100, 100]
        );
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
            [12_898, 173_346, 644_901, 85_000_000].map(tenths_of_mm),
            [500, 6_720, 25_000, 3_295_078]
        );
    }
}
