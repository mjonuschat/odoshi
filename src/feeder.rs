//! When the feeder feeds, holds, pulls back or rests.

use crate::input::{Input, Level};
use crate::moonraker::PrintState;
use crate::motion::{InputSample, MoveError, steps_for_mm};
use crate::pause::Report;

/// Comb pulses after which a fill is done, about half the travel of the buffer.
pub const PULSES_PER_FILL: u32 = 5;

/// How long inserted filament must lie at Inlet 1 before it is pulled in.
const INSERTED_MS: u64 = 500;

/// How long the buffer must stay away from rest before Loading counts as done. Drag lets it spring
/// back at once, and a printer takes longer than this to empty it.
const ARRIVED_MS: u64 = 500;

/// A hold that ends sooner than this did not hold.
const SHORT_HOLD_MS: u64 = 200;

/// Short holds in a row that end automatic feeding.
const MAX_SHORT_HOLDS: u8 = 3;

/// Time between two reports of the filament fed.
const REPORT_PERIOD_MS: u64 = 600_000;

/// Longest feed from Inlet 1 to Inlet 2.
const PARKING_STEPS: u32 = steps_for_mm(50);

/// Longest feed from the gear to the extruder.
const LOADING_STEPS: u32 = steps_for_mm(2_000);

/// Longest feed in one fill.
const FILL_STEPS: u32 = steps_for_mm(60);

/// Feed that takes the tail of the filament out of the gear.
const TAIL_STEPS: u32 = steps_for_mm(10);

/// Longest pull until the buffer is at rest.
const BUFFER_RETURN_STEPS: u32 = steps_for_mm(30);

/// Pull before that push, so that filament which is free cannot reach the extruder's gear again.
const SLACK_STEPS: u32 = steps_for_mm(15);

/// Push that shows whether the printer holds the filament.
const PROBE_STEPS: u32 = steps_for_mm(10);

/// How long the buffer has to stay away from rest after that push. Drag lets it spring back.
const SPRING_BACK_MS: u64 = 500;

/// Longest pull until the filament is out.
const EJECT_STEPS: u32 = steps_for_mm(2_500);

/// Longest pull after the filament has left Inlet 2.
const EJECT_PAST_GEAR_STEPS: u32 = steps_for_mm(50);

/// What the feeder is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// No filament.
    Empty,
    /// Pulling filament from Inlet 1 into the gear.
    Parking,
    /// Filament is in, and the motor is off.
    Ready,
    /// Feeding filament to the extruder.
    Loading,
    /// Keeping the buffer filled.
    Automatic,
    /// Bringing the filament back out.
    Unloading,
    /// The spool is empty, and the gear still holds the end of the filament.
    EndHeld,
}

/// What the motor should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Switched off.
    Off,
    /// Standing still with its hold current.
    Hold,
    /// Moving filament toward the printer.
    Feed,
    /// Moving filament back from the printer.
    PullBack,
}

/// Why the feeder gave up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Inserted filament did not reach Inlet 2.
    NotGripped,
    /// The buffer never left rest while loading.
    ExtruderNotReached,
    /// A fill went its full distance without filling the buffer.
    NotFilling,
    /// The buffer kept springing back right after a fill.
    NotHolding,
    /// The printer used filament without a buffer refill.
    NoFeed,
    /// The buffer did not come back to rest before unloading.
    BufferStuck,
    /// The filament did not come out.
    NotEjected,
    /// The motor cannot be used.
    Motor(MoveError),
}

/// Something worth reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// The state changed.
    Entered(State),
    /// The feeder stopped because of a problem.
    GaveUp(Problem),
    /// The end of the filament has left the gear.
    SpoolEmpty,
    /// The spool is empty, and the end of the filament stays in the gear.
    EndHeld,
    /// The printer holds the filament, so it was not pulled out.
    HeldByPrinter,
    /// The gear has let go of the filament, but Inlet 1 still sees it.
    PullOut,
    /// Load was pressed while the buffer is away from rest.
    LoadIgnored,
    /// Totals since automatic feeding began.
    Fed {
        /// Steps fed.
        steps: u64,
        /// Fills completed.
        refills: u32,
    },
}

impl Note {
    /// Whether the buzzer sounds for this note.
    pub fn beeps(&self) -> bool {
        matches!(
            self,
            Note::GaveUp(_)
                | Note::SpoolEmpty
                | Note::EndHeld
                | Note::HeldByPrinter
                | Note::PullOut
        )
    }
}

/// The notes of one update, in the order they are to be reported.
pub type Notes = heapless::Vec<Note, 4>;

/// What came of one update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// What is to be reported.
    pub notes: Notes,
    /// Whether a button was newly pressed, even if that had no effect.
    pub pressed: bool,
}

/// A [`State`] with the part of it that is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Empty {
        /// Since when Inlet 1 has seen filament without a break.
        inserted_ms: Option<u64>,
    },
    Parking {
        then_load: bool,
    },
    Ready,
    Loading,
    /// Loading has filled the buffer. It only counts if the buffer stays full.
    Arrived {
        since_ms: u64,
    },
    Fill,
    Hold {
        since_ms: u64,
        /// Comb pulses counted when the hold began.
        filled_at: u32,
    },
    /// Feeding the tail out of the gear, from Automatic or else from Loading.
    FeedOut {
        automatic: bool,
    },
    /// Pulling back until the buffer is at rest.
    EmptyBuffer {
        automatic: bool,
    },
    /// Pulling back a little before the push.
    Slack {
        automatic: bool,
    },
    /// Pushing to see whether the printer holds the filament.
    Probe {
        automatic: bool,
    },
    /// Waiting to see whether the buffer springs back after the push.
    Settle {
        automatic: bool,
        since_ms: u64,
    },
    Eject {
        limit: u32,
    },
    /// The end of an empty spool is held in the gear.
    EndHeld {
        /// Since when neither inlet has seen filament.
        gone_ms: Option<u64>,
    },
    /// Pushing the held end into the tube, until it has passed Inlet 2.
    Push,
    /// Feeding it the rest of the way out of the gear.
    PushTail,
    /// Pulling the held end, which the printer has let go of, out of the back.
    PullEnd {
        limit: u32,
    },
}

/// A new press, by the buttons that are down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Load,
    Retract,
    Both,
}

/// Decides what the motor does from the inputs, the distance moved and the time.
#[derive(Debug, Clone)]
pub struct Feeder {
    mode: Mode,
    /// Steps moved in the current mode.
    distance: u32,
    /// Both buttons were seen released since the last press.
    armed: bool,
    /// Outlet levels of the previous sample.
    outlet1: Level,
    outlet2: Level,
    /// The end of an empty spool is to stay in the gear.
    keep_end: bool,
    /// Whether the printer was last known to be printing, and what has been acted on.
    printing: Option<bool>,
    seen_printing: Option<bool>,
    /// The motor let go because the print stopped, and is to take hold when it goes on.
    let_go: bool,
    printer_report: Option<Report>,
    warm: Option<bool>,
    cold_release_minutes: Option<u16>,
    heated_only: bool,
    quiet_since: Option<u64>,
    /// Levels of the filament and buffer sensors in the previous sample.
    filament_levels: [Level; 4],
    timeout_released: bool,
    no_feed_baseline: Option<(f64, u32)>,
    /// Comb pulses since the buffer was last seen to reach rest.
    pulses: u32,
    short_holds: u8,
    fed: u64,
    refills: u32,
    report_at_ms: u64,
}

impl Feeder {
    /// Starts idle, with the motor off.
    pub fn new(sample: &InputSample) -> Feeder {
        Feeder {
            mode: idle(sample),
            distance: 0,
            armed: false,
            outlet1: level(sample, Input::Outlet1),
            outlet2: level(sample, Input::Outlet2),
            keep_end: false,
            printing: None,
            seen_printing: None,
            let_go: false,
            printer_report: None,
            warm: None,
            cold_release_minutes: Some(10),
            heated_only: false,
            quiet_since: None,
            filament_levels: filament_levels(sample),
            timeout_released: false,
            no_feed_baseline: None,
            pulses: 0,
            short_holds: 0,
            fed: 0,
            refills: 0,
            report_at_ms: 0,
        }
    }

    /// Takes the inputs at `now_ms` into account. To be called every millisecond.
    ///
    /// Unless the display is `awake`, a press has no effect here, because it is meant to wake it.
    pub fn update(&mut self, now_ms: u64, sample: &InputSample, awake: bool) -> Update {
        // Buttons do not count: one that does something ends the hold anyway, and one that only wakes
        // the display must change nothing.
        let levels = filament_levels(sample);
        let filament_moved = core::mem::replace(&mut self.filament_levels, levels) != levels;
        let press = self.observe(sample);
        if filament_moved || self.action() != Action::Hold {
            self.quiet_since = None;
        }
        if press.is_some() && awake {
            self.timeout_released = false;
        }
        let changed = match press
            .filter(|_| awake)
            .and_then(|press| self.pressed(press, sample))
        {
            Some(change) => Some(change),
            None => self.advance(now_ms, sample),
        };
        let mut notes = match changed {
            Some((mode, reason)) => self.enter(now_ms, mode, reason),
            None => Notes::new(),
        };
        if self.no_feed() {
            notes = self.enter(now_ms, Mode::Ready, Some(Note::GaveUp(Problem::NoFeed)));
            self.no_feed_baseline = None;
        }
        if self.state() == State::Automatic && now_ms >= self.report_at_ms {
            self.report_at_ms += REPORT_PERIOD_MS;
            push(&mut notes, self.totals());
        }
        Update {
            notes,
            pressed: press.is_some(),
        }
    }

    /// Sets whether the end of an empty spool is to stay in the gear.
    pub fn set_keep_end(&mut self, keep: bool) {
        self.keep_end = keep;
    }

    /// Sets whether the printer is printing, or `None` while it cannot be asked.
    pub fn set_printing(&mut self, printing: Option<bool>) {
        self.printing = printing.or(self.printing);
    }

    /// Sets hotend warmth and the configured cold idle delay.
    pub fn set_cold_release(&mut self, warm: Option<bool>, minutes: Option<u16>) {
        self.warm = warm;
        self.cold_release_minutes = minutes;
    }

    /// Sets whether a nozzle that is known to be cold is left without refills.
    pub fn set_heated_only(&mut self, heated_only: bool) {
        self.heated_only = heated_only;
    }

    /// Sets the current printer report, or `None` while disconnected.
    pub fn set_printer_report(&mut self, report: Option<Report>) {
        self.printer_report = report;
        if report.is_none() {
            self.no_feed_baseline = None;
        }
    }

    /// Forgets the no-feed baseline after changing printer.
    pub fn forget_printer(&mut self) {
        self.no_feed_baseline = None;
        self.printer_report = None;
    }

    fn no_feed(&mut self) -> bool {
        let Some(report) = self.printer_report.filter(|r| {
            self.state() == State::Automatic
                && r.state == PrintState::Printing
                && r.used_mm.is_finite()
        }) else {
            self.no_feed_baseline = None;
            return false;
        };
        let Some((start, refills)) = self.no_feed_baseline else {
            self.no_feed_baseline = Some((report.used_mm, self.refills));
            return false;
        };
        if self.refills != refills || report.used_mm < start {
            self.no_feed_baseline = Some((report.used_mm, self.refills));
            return false;
        }
        report.used_mm - start >= 100.0
    }

    /// Counts `steps` that are about to be sent, or were just sent, for the current action.
    pub fn moved(&mut self, steps: u16) {
        self.distance = self.distance.saturating_add(u32::from(steps));
        if self.state() == State::Automatic {
            self.fed += u64::from(steps);
        }
    }

    /// Ends whatever the feeder was doing because the motor failed.
    pub fn failed(&mut self, now_ms: u64, sample: &InputSample, error: MoveError) -> Update {
        // A press in this sample was meant to stop the motor. It must not start it again.
        let pressed = self.observe(sample).is_some();
        let reason = Note::GaveUp(Problem::Motor(error));
        let mode = match self.mode {
            Mode::EndHeld { .. } | Mode::Push | Mode::PushTail | Mode::PullEnd { .. } => END_HELD,
            _ => idle(sample),
        };
        Update {
            notes: self.enter(now_ms, mode, Some(reason)),
            pressed,
        }
    }

    /// What the motor should do now.
    pub fn action(&self) -> Action {
        match self.mode {
            Mode::Empty { .. } | Mode::Ready | Mode::EndHeld { .. } => Action::Off,
            Mode::Arrived { .. } | Mode::Hold { .. } | Mode::Settle { .. } => Action::Hold,
            Mode::Parking { .. }
            | Mode::Loading
            | Mode::Fill
            | Mode::FeedOut { .. }
            | Mode::Probe { .. }
            | Mode::Push
            | Mode::PushTail => Action::Feed,
            Mode::EmptyBuffer { .. }
            | Mode::Slack { .. }
            | Mode::Eject { .. }
            | Mode::PullEnd { .. } => Action::PullBack,
        }
    }

    /// The current state.
    pub fn state(&self) -> State {
        match self.mode {
            Mode::Empty { .. } => State::Empty,
            Mode::Parking { .. } => State::Parking,
            Mode::Ready => State::Ready,
            Mode::Loading
            | Mode::Arrived { .. }
            | Mode::FeedOut { automatic: false }
            | Mode::Push
            | Mode::PushTail => State::Loading,
            Mode::Fill | Mode::Hold { .. } | Mode::FeedOut { automatic: true } => State::Automatic,
            Mode::EmptyBuffer { .. }
            | Mode::Slack { .. }
            | Mode::Probe { .. }
            | Mode::Settle { .. }
            | Mode::Eject { .. }
            | Mode::PullEnd { .. } => State::Unloading,
            Mode::EndHeld { .. } => State::EndHeld,
        }
    }

    /// How full the buffer is, from 0 to [`PULSES_PER_FILL`]. Only 0 is certain, because the comb
    /// does not show which way the buffer moves.
    pub fn buffer(&self) -> u8 {
        if self.outlet1 == Level::High {
            return 0;
        }
        let pulses = match self.mode {
            // While the motor stands still, the printer empties the buffer.
            Mode::Hold { filled_at, .. } => PULSES_PER_FILL.saturating_sub(self.pulses - filled_at),
            _ => self.pulses,
        };
        pulses.clamp(1, PULSES_PER_FILL) as u8
    }

    /// Follows the comb and the buttons, and returns a new press.
    fn observe(&mut self, sample: &InputSample) -> Option<Press> {
        let outlet1 = level(sample, Input::Outlet1);
        let outlet2 = level(sample, Input::Outlet2);
        if (self.outlet2, outlet2) == (Level::Low, Level::High) {
            self.pulses = self.pulses.saturating_add(1);
        }
        // Reset on reaching rest, not on leaving it: the first pulse can come before Outlet 1
        // changes.
        if (self.outlet1, outlet1) == (Level::Low, Level::High) {
            self.pulses = 0;
        }
        (self.outlet1, self.outlet2) = (outlet1, outlet2);

        let down = |button| level(sample, button) == Level::Low;
        let press = match (down(Input::Load), down(Input::Retract)) {
            (false, false) => {
                self.armed = true;
                return None;
            }
            (true, false) => Press::Load,
            (false, true) => Press::Retract,
            (true, true) => Press::Both,
        };
        core::mem::take(&mut self.armed).then_some(press)
    }

    /// The change that `press` makes, if any.
    fn pressed(&self, press: Press, sample: &InputSample) -> Option<(Mode, Option<Note>)> {
        let at_rest = high(sample, Input::Outlet1);
        let mode = match (self.mode, press) {
            (Mode::Empty { .. }, _) | (Mode::Ready, Press::Both) => return None,
            // Without filament, Ready is about to become Empty.
            (Mode::Ready, _) if !high(sample, Input::Inlet1) => return None,
            (Mode::Ready, Press::Load) if !at_rest => {
                return Some((Mode::Ready, Some(Note::LoadIgnored)));
            }
            (Mode::Ready, Press::Load) if high(sample, Input::Inlet2) => Mode::Loading,
            (Mode::Ready, Press::Load) => Mode::Parking { then_load: true },
            (Mode::Ready, Press::Retract) => unloading(false, at_rest),
            (Mode::Fill | Mode::Hold { .. }, Press::Retract) => unloading(true, at_rest),
            (Mode::FeedOut { .. }, _) => Mode::Empty { inserted_ms: None },
            (Mode::EndHeld { .. }, Press::Both) => return None,
            (Mode::EndHeld { .. }, Press::Load) => Mode::Push,
            // The printer has let go once it has pushed the end back to Inlet 1.
            (Mode::EndHeld { .. }, Press::Retract) if high(sample, Input::Inlet1) => {
                Mode::PullEnd { limit: EJECT_STEPS }
            }
            (Mode::EndHeld { .. }, Press::Retract) => {
                return Some((END_HELD, Some(Note::HeldByPrinter)));
            }
            (Mode::Push | Mode::PushTail | Mode::PullEnd { .. }, _) => END_HELD,
            _ => Mode::Ready,
        };
        Some((mode, None))
    }

    /// The change that the sensors, the distance or the time make, if any.
    fn advance(&mut self, now_ms: u64, sample: &InputSample) -> Option<(Mode, Option<Note>)> {
        let inlet1 = high(sample, Input::Inlet1);
        let inlet2 = high(sample, Input::Inlet2);
        let at_rest = high(sample, Input::Outlet1);
        let spool_ended = !inlet1 && !inlet2;
        let go = |mode| Some((mode, None));
        let give_up = |problem| Some((Mode::Ready, Some(Note::GaveUp(problem))));

        // Only a change counts, so that loading works as ever while the printer is idle.
        let was_printing = core::mem::replace(&mut self.seen_printing, self.printing);
        match (was_printing, self.printing, self.mode) {
            (Some(true), Some(false), Mode::Fill | Mode::Hold { .. }) => {
                self.let_go = true;
                return go(Mode::Ready);
            }
            (Some(false), Some(true), Mode::Ready) if self.let_go && inlet1 && inlet2 => {
                return go(match at_rest {
                    true => Mode::Fill,
                    false => Mode::Hold {
                        since_ms: now_ms,
                        filled_at: self.pulses,
                    },
                });
            }
            _ => {}
        }

        let known_idle_cold = self
            .printer_report
            .is_some_and(|r| r.state != PrintState::Printing)
            && self.warm == Some(false);
        if known_idle_cold && matches!(self.mode, Mode::Hold { .. }) {
            if let Some(minutes) = self.cold_release_minutes {
                let since = *self.quiet_since.get_or_insert(now_ms);
                if now_ms.saturating_sub(since) >= u64::from(minutes) * 60_000 {
                    self.timeout_released = true;
                    self.quiet_since = None;
                    return go(Mode::Ready);
                }
            } else {
                self.quiet_since = None;
            }
        } else {
            self.quiet_since = None;
        }
        if self.timeout_released
            && matches!(self.mode, Mode::Ready)
            && inlet1
            && inlet2
            && self.printer_report.is_some()
            && (self.warm == Some(true)
                || self
                    .printer_report
                    .is_some_and(|r| r.state == PrintState::Printing))
        {
            self.timeout_released = false;
            return go(if at_rest {
                Mode::Fill
            } else {
                Mode::Hold {
                    since_ms: now_ms,
                    filled_at: self.pulses,
                }
            });
        }

        match self.mode {
            Mode::Empty { .. } if !inlet1 => {
                self.mode = Mode::Empty { inserted_ms: None };
                None
            }
            Mode::Empty { inserted_ms } => {
                let since_ms = inserted_ms.unwrap_or(now_ms);
                if now_ms - since_ms < INSERTED_MS {
                    self.mode = Mode::Empty {
                        inserted_ms: Some(since_ms),
                    };
                    None
                } else if inlet2 {
                    go(Mode::Ready)
                } else {
                    go(Mode::Parking { then_load: false })
                }
            }
            Mode::Parking { .. } | Mode::Ready if !inlet1 => go(Mode::Empty { inserted_ms: None }),
            Mode::Parking { then_load: true } if inlet2 => go(Mode::Loading),
            Mode::Parking { then_load: false } if inlet2 => go(Mode::Ready),
            Mode::Parking { .. } if self.distance >= PARKING_STEPS => give_up(Problem::NotGripped),
            Mode::Loading | Mode::Arrived { .. } | Mode::Fill | Mode::Hold { .. }
                if self.keep_end && !inlet1 && inlet2 =>
            {
                Some((END_HELD, Some(Note::EndHeld)))
            }
            Mode::Loading | Mode::Arrived { .. } if spool_ended => {
                go(Mode::FeedOut { automatic: false })
            }
            // Drag in the tube can fill the buffer while the filament is still on its way.
            Mode::Loading if self.pulses >= PULSES_PER_FILL && !at_rest => {
                go(Mode::Arrived { since_ms: now_ms })
            }
            Mode::Loading if self.distance >= LOADING_STEPS => give_up(Problem::ExtruderNotReached),
            Mode::Arrived { .. } if at_rest => go(Mode::Loading),
            Mode::Arrived { since_ms } if now_ms - since_ms >= ARRIVED_MS => go(Mode::Hold {
                since_ms: now_ms,
                filled_at: self.pulses,
            }),
            Mode::Fill | Mode::Hold { .. } if spool_ended => go(Mode::FeedOut { automatic: true }),
            Mode::Fill if self.pulses >= PULSES_PER_FILL => {
                self.refills += 1;
                go(Mode::Hold {
                    since_ms: now_ms,
                    filled_at: self.pulses,
                })
            }
            Mode::Fill if self.distance >= FILL_STEPS => give_up(Problem::NotFilling),
            // An unknown temperature refills, so that feeding never depends on the network.
            Mode::Hold { since_ms, .. }
                if at_rest && !(self.heated_only && self.warm == Some(false)) =>
            {
                if now_ms - since_ms < SHORT_HOLD_MS {
                    self.short_holds += 1;
                } else {
                    self.short_holds = 0;
                }
                if self.short_holds >= MAX_SHORT_HOLDS {
                    give_up(Problem::NotHolding)
                } else {
                    go(Mode::Fill)
                }
            }
            Mode::FeedOut { .. } if self.distance >= TAIL_STEPS => {
                Some((Mode::Empty { inserted_ms: None }, Some(Note::SpoolEmpty)))
            }
            Mode::EmptyBuffer { .. }
            | Mode::Slack { .. }
            | Mode::Probe { .. }
            | Mode::Settle { .. }
            | Mode::Eject { .. }
                if !inlet1 =>
            {
                go(Mode::Empty { inserted_ms: None })
            }
            Mode::EmptyBuffer { automatic } if at_rest => go(Mode::Slack { automatic }),
            Mode::EmptyBuffer { .. } if self.distance >= BUFFER_RETURN_STEPS => {
                give_up(Problem::BufferStuck)
            }
            Mode::Slack { automatic } if self.distance >= SLACK_STEPS => {
                go(Mode::Probe { automatic })
            }
            Mode::Probe { automatic } if self.distance >= PROBE_STEPS => go(Mode::Settle {
                automatic,
                since_ms: now_ms,
            }),
            Mode::Settle { .. } if at_rest => go(Mode::Eject { limit: EJECT_STEPS }),
            Mode::Settle {
                automatic,
                since_ms,
            } if now_ms - since_ms >= SPRING_BACK_MS => {
                let back = if automatic { Mode::Fill } else { Mode::Ready };
                Some((back, Some(Note::HeldByPrinter)))
            }
            Mode::Eject { limit } => {
                if self.distance >= limit {
                    // Once the end is back through the gear, the motor cannot move it any more.
                    return match inlet2 {
                        true => give_up(Problem::NotEjected),
                        false => Some((Mode::Ready, Some(Note::PullOut))),
                    };
                }
                if !inlet2 {
                    // The distance only grows, so the first of these limits stays.
                    let limit = limit.min(self.distance + EJECT_PAST_GEAR_STEPS);
                    self.mode = Mode::Eject { limit };
                }
                None
            }
            Mode::EndHeld { .. } if !spool_ended => {
                self.mode = END_HELD;
                None
            }
            Mode::EndHeld { gone_ms } => {
                let since_ms = gone_ms.unwrap_or(now_ms);
                if now_ms - since_ms >= INSERTED_MS {
                    return go(Mode::Empty { inserted_ms: None });
                }
                self.mode = Mode::EndHeld {
                    gone_ms: Some(since_ms),
                };
                None
            }
            Mode::Push if !inlet2 => go(Mode::PushTail),
            Mode::Push if self.distance >= PARKING_STEPS => {
                Some((END_HELD, Some(Note::GaveUp(Problem::NotGripped))))
            }
            Mode::PushTail if self.distance >= TAIL_STEPS => go(Mode::Empty { inserted_ms: None }),
            Mode::PullEnd { limit } => {
                if self.distance >= limit {
                    // As for `Eject`.
                    return match (inlet1, inlet2) {
                        (false, false) => go(Mode::Empty { inserted_ms: None }),
                        (true, false) => Some((Mode::Ready, Some(Note::PullOut))),
                        (_, true) => Some((END_HELD, Some(Note::GaveUp(Problem::NotEjected)))),
                    };
                }
                if !inlet2 {
                    // As for `Eject`, the first of these limits stays.
                    let limit = limit.min(self.distance + EJECT_PAST_GEAR_STEPS);
                    self.mode = Mode::PullEnd { limit };
                }
                None
            }
            _ => None,
        }
    }

    /// Changes to `mode` and returns the notes about it.
    fn enter(&mut self, now_ms: u64, mode: Mode, reason: Option<Note>) -> Notes {
        let mut notes = Notes::new();
        let before = self.state();
        // The two metres of Loading count across every time the buffer springs back.
        if !matches!(
            (self.mode, mode),
            (Mode::Loading, Mode::Arrived { .. }) | (Mode::Arrived { .. }, Mode::Loading)
        ) {
            self.distance = 0;
        }
        self.mode = mode;
        let after = self.state();
        // Unloading keeps the wish, because a refused Retract leaves the filament in.
        if !matches!(after, State::Ready | State::Unloading) {
            self.timeout_released = false;
            self.let_go = false;
        }

        if before == State::Automatic && after != before {
            push(&mut notes, self.totals());
        }
        if let Some(reason) = reason {
            push(&mut notes, reason);
        }
        if after != before {
            push(&mut notes, Note::Entered(after));
            if after == State::Automatic {
                self.short_holds = 0;
                self.report_at_ms = now_ms + REPORT_PERIOD_MS;
                if before == State::Loading {
                    self.fed = 0;
                    self.refills = 0;
                }
            }
        }
        notes
    }

    fn totals(&self) -> Note {
        Note::Fed {
            steps: self.fed,
            refills: self.refills,
        }
    }
}

/// Holding the end, with a filament still seen at one of the inlets.
const END_HELD: Mode = Mode::EndHeld { gone_ms: None };

fn filament_levels(sample: &InputSample) -> [Level; 4] {
    [Input::Inlet1, Input::Inlet2, Input::Outlet1, Input::Outlet2].map(|input| level(sample, input))
}

/// The mode without any movement that fits the filament at Inlet 1.
fn idle(sample: &InputSample) -> Mode {
    if high(sample, Input::Inlet1) {
        Mode::Ready
    } else {
        Mode::Empty { inserted_ms: None }
    }
}

/// The first part of unloading. `automatic` is where held filament returns to.
fn unloading(automatic: bool, at_rest: bool) -> Mode {
    if at_rest {
        Mode::Slack { automatic }
    } else {
        Mode::EmptyBuffer { automatic }
    }
}

fn level(sample: &InputSample, input: Input) -> Level {
    sample.settled[input as usize]
}

fn high(sample: &InputSample, input: Input) -> bool {
    level(sample, input) == Level::High
}

fn push(notes: &mut Notes, note: Note) {
    // Cannot overflow: one update gives at most the totals, a reason and a new state.
    let _ = notes.push(note);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::BURST_STEPS;

    const MM_PER_STEP: f64 = 24.81 / 6_400.0;
    const STEPS_PER_MS: f64 = 5.158;
    const BUFFER_MM: f64 = 21.4;
    const COMB_MM: f64 = 2.14;
    const FULL_SPOOL: f64 = -1.0e9;

    #[derive(Clone, Copy)]
    enum Button {
        Load,
        Retract,
    }

    /// A feeder with its buffer, the tube, the printer and the spool. One tick is 1 ms.
    struct Sim {
        feeder: Feeder,
        now_ms: u64,
        /// Filament tip and tail, in mm past the gear. The tail starts far behind it.
        tip: f64,
        tail: f64,
        /// Distance from the gear to the extruder.
        tube: f64,
        /// Filled part of the buffer, 0 to 21.4 mm.
        buffer: f64,
        fullest: f64,
        /// The buffer keeps its value whatever happens.
        stuck_buffer: bool,
        /// Drag in the tube: the buffer gives way while the filament still travels, and springs
        /// back when the motor stops.
        drag: bool,
        /// The extruder grips the filament, so pulling does not move it past the buffer.
        gripped: bool,
        /// The gear cannot move filament whose end has gone back through it.
        lets_go: bool,
        /// Whether the gear moves filament, whether it holds it at standstill, and whether what it
        /// moves arrives in the buffer.
        grips: bool,
        holds: bool,
        arrives: bool,
        /// Whether the display is on, and how many presses were reported.
        awake: bool,
        presses: u32,
        /// Filament that the printer takes in this millisecond, in mm; negative for a retraction.
        printer: fn(u64) -> f64,
        pressed: [bool; 2], // load, retract
        notes: Vec<(u64, Note)>,
        /// Steps sent forward and back.
        fed: u64,
        pulled: u64,
        /// Part of a step that is still to be sent.
        step_part: f64,
        /// Ticks at rest since the first Hold: the current run and the longest one.
        held_once: bool,
        empty_ms: u64,
        longest_empty_ms: u64,
    }

    impl Sim {
        /// No filament, an idle printer, and everything works.
        fn new() -> Sim {
            Sim {
                feeder: Feeder::new(&idle_sample()),
                now_ms: 0,
                tip: -100.0,
                tail: FULL_SPOOL,
                tube: 500.0,
                buffer: 0.0,
                fullest: 0.0,
                stuck_buffer: false,
                drag: false,
                gripped: false,
                lets_go: false,
                grips: true,
                holds: true,
                arrives: true,
                awake: true,
                presses: 0,
                printer: |_| 0.0,
                pressed: [false, false],
                notes: Vec::new(),
                fed: 0,
                pulled: 0,
                step_part: 0.0,
                held_once: false,
                empty_ms: 0,
                longest_empty_ms: 0,
            }
        }

        fn insert(&mut self) {
            self.tip = -8.0;
        }

        fn sample(&self) -> InputSample {
            let mut levels = [Level::High; Input::COUNT];
            let mut set = |input: Input, high| levels[input as usize] = Level::from_is_high(high);
            set(Input::Inlet1, self.tip >= -9.0 && self.tail < -9.0);
            set(Input::Inlet2, self.tip >= 0.0 && self.tail < 0.0);
            set(Input::Outlet1, self.at_rest());
            let comb = (self.buffer / COMB_MM).fract();
            set(Input::Outlet2, (0.05..0.55).contains(&comb));
            set(Input::Load, !self.pressed[0]);
            set(Input::Retract, !self.pressed[1]);
            InputSample {
                sampled_us: self.now_ms * 1_000,
                changed_us: 0,
                settled: levels,
            }
        }

        fn at_rest(&self) -> bool {
            self.buffer < 0.1
        }

        fn tick(&mut self) {
            self.now_ms += 1;
            let buffer_before = self.buffer;
            let action = self.feeder.action();
            match action {
                Action::Feed => {
                    let (steps, distance) = self.send_steps();
                    self.fed += steps;
                    if self.grips {
                        self.tail += distance;
                        self.tip += distance;
                        let past_tube = self.tip - self.tube;
                        if past_tube > 0.0 {
                            self.tip = self.tube;
                            if self.arrives {
                                self.buffer += past_tube;
                            }
                        } else if self.drag {
                            self.buffer += distance / 2.0;
                        }
                    }
                }
                Action::PullBack => {
                    let (steps, distance) = self.send_steps();
                    self.pulled += steps;
                    if self.grips && !(self.lets_go && self.tip < 0.0) {
                        let from_buffer = distance.min(self.buffer);
                        self.buffer -= from_buffer;
                        let beyond = match self.gripped {
                            true => 0.0,
                            false => distance - from_buffer,
                        };
                        self.tail -= from_buffer + beyond;
                        self.tip -= beyond;
                    }
                }
                Action::Off | Action::Hold => {}
            }
            if self.tip >= self.tube {
                self.buffer -= (self.printer)(self.now_ms);
            }
            let springs_back = self.drag && self.tip < self.tube;
            if action == Action::Off || (action == Action::Hold && (!self.holds || springs_back)) {
                self.buffer = 0.0;
            }
            self.buffer = if self.stuck_buffer {
                buffer_before
            } else {
                self.buffer.clamp(0.0, BUFFER_MM)
            };
            self.fullest = self.fullest.max(self.buffer);

            let sample = self.sample();
            let update = self.feeder.update(self.now_ms, &sample, self.awake);
            self.presses += u32::from(update.pressed);
            for note in update.notes {
                self.notes.push((self.now_ms, note));
            }

            self.held_once |= self.feeder.action() == Action::Hold;
            self.empty_ms = if self.held_once && self.at_rest() {
                self.empty_ms + 1
            } else {
                0
            };
            self.longest_empty_ms = self.longest_empty_ms.max(self.empty_ms);
        }

        /// Sends the whole steps due in this tick and returns them with the distance they cover.
        fn send_steps(&mut self) -> (u64, f64) {
            self.step_part += STEPS_PER_MS;
            let steps = self.step_part.floor();
            self.step_part -= steps;
            assert!(steps <= f64::from(BURST_STEPS));
            self.feeder.moved(steps as u16);
            (steps as u64, steps * MM_PER_STEP)
        }

        fn run(&mut self, ms: u64) {
            for _ in 0..ms {
                self.tick();
            }
        }

        fn press(&mut self, button: Button) {
            self.pressed[button as usize] = true;
            self.run(100);
            self.pressed[button as usize] = false;
            self.run(100);
        }

        /// Loads new filament until the first fill is done.
        fn automatic(&mut self) {
            self.insert();
            self.run(2_000);
            self.press(Button::Load);
            self.run_until("automatic feeding holds", |s| {
                s.feeder.state() == State::Automatic && s.feeder.action() == Action::Hold
            });
        }

        fn run_until(&mut self, what: &str, done: impl Fn(&Sim) -> bool) {
            for _ in 0..600_000 {
                if done(self) {
                    return;
                }
                self.tick();
            }
            panic!("never reached: {what}");
        }

        fn run_until_rest(&mut self) {
            self.run_until("buffer at rest", Sim::at_rest);
        }

        fn run_until_action(&mut self, action: Action) {
            self.run_until("action", |s| s.feeder.action() == action);
        }

        fn run_until_state(&mut self, state: State) {
            self.run_until("state", |s| s.feeder.state() == state);
        }

        fn run_until_inlet1_empty(&mut self) {
            self.run_until("inlet 1 empty", |s| {
                s.sample().settled[Input::Inlet1 as usize] == Level::Low
            });
        }

        fn has(&self, wanted: Note) -> bool {
            self.notes.iter().any(|(_, note)| *note == wanted)
        }

        /// The latest reason for giving up.
        fn gave_up(&self) -> Option<Problem> {
            self.notes.iter().rev().find_map(|(_, note)| match note {
                Note::GaveUp(problem) => Some(*problem),
                _ => None,
            })
        }

        /// Every state entered so far.
        fn states(&self) -> Vec<State> {
            let entered = |(_, note): &(u64, Note)| match note {
                Note::Entered(state) => Some(*state),
                _ => None,
            };
            self.notes.iter().filter_map(entered).collect()
        }
    }

    /// No filament, the buffer at rest and both buttons released.
    fn idle_sample() -> InputSample {
        let mut levels = [Level::High; Input::COUNT];
        for input in [Input::Inlet1, Input::Inlet2, Input::Outlet2] {
            levels[input as usize] = Level::Low;
        }
        InputSample {
            sampled_us: 0,
            changed_us: 0,
            settled: levels,
        }
    }

    fn mm(steps: u64) -> f64 {
        steps as f64 * MM_PER_STEP
    }

    #[test]
    fn inserted_filament_parks_after_half_a_second() {
        let mut s = Sim::new();
        s.insert();
        s.run(495);
        assert_eq!((s.feeder.state(), s.fed), (State::Empty, 0));
        s.run(1_500);
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Ready, Action::Off)
        );
        assert!(s.tip >= 0.0 && s.tip < 0.5, "{}", s.tip);
    }

    #[test]
    fn without_a_grip_load_never_starts_the_long_feed() {
        let mut s = Sim::new();
        s.grips = false;
        s.insert();
        s.run(4_000);
        assert_eq!(s.gave_up(), Some(Problem::NotGripped));
        s.notes.clear();
        s.press(Button::Load);
        s.run(200_000);
        assert_eq!(s.gave_up(), Some(Problem::NotGripped));
        assert!(!s.has(Note::Entered(State::Loading)));
        assert!((99.0..102.0).contains(&mm(s.fed)), "{}", mm(s.fed));
    }

    #[test]
    fn after_a_restart_nothing_moves_and_load_parks_first() {
        let mut s = Sim::new();
        s.insert();
        s.feeder = Feeder::new(&s.sample());
        s.run(10_000);
        assert_eq!((s.feeder.state(), s.fed), (State::Ready, 0));
        s.press(Button::Load);
        s.run(40_000);
        let states: Vec<_> = s.states();
        assert_eq!(states, [State::Parking, State::Loading, State::Automatic]);
    }

    #[test]
    fn load_reaches_the_extruder_and_holds_half_a_buffer() {
        let mut s = Sim::new();
        s.automatic();
        s.run(5 * 3_600_000); // a pause of five hours
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Automatic, Action::Hold)
        );
        assert!((8.0..10.0).contains(&s.buffer), "{}", s.buffer); // five pulses, not six
        assert_eq!(s.gave_up(), None);
        assert_eq!(
            s.notes
                .iter()
                .filter(|(_, n)| matches!(n, Note::Fed { .. }))
                .count(),
            30
        );
    }

    #[test]
    fn long_print_with_retractions_never_starves_or_overfills() {
        let mut s = Sim::new();
        // 5 mm/s, and every two seconds 1.5 mm back and forth at 30 mm/s.
        s.printer = |ms| match ms % 2_000 {
            0..50 => -0.03,
            50..100 => 0.03,
            _ => 0.005,
        };
        s.automatic();
        s.run(2 * 3_600_000);
        assert_eq!((s.gave_up(), s.feeder.state()), (None, State::Automatic));
        assert!(s.fullest < 14.0, "{}", s.fullest);
        assert!(s.longest_empty_ms <= 20, "{}", s.longest_empty_ms);
    }

    #[test]
    fn fast_printing_is_kept_up_with() {
        let mut s = Sim::new();
        s.printer = |_| 0.015;
        s.automatic();
        s.run(600_000);
        assert_eq!((s.gave_up(), s.feeder.state()), (None, State::Automatic));
    }

    #[test]
    fn a_tangle_or_a_loose_tube_ends_after_sixty_millimetres() {
        for tangle in [true, false] {
            let mut s = Sim::new();
            s.automatic();
            s.printer = |_| 0.005;
            s.run(60_000);
            if tangle {
                s.grips = false
            } else {
                s.arrives = false
            }
            s.run_until_rest();
            let before = s.fed;
            s.run(60_000);
            assert_eq!(s.gave_up(), Some(Problem::NotFilling));
            assert_eq!(
                (s.feeder.state(), s.feeder.action()),
                (State::Ready, Action::Off)
            );
            assert!(
                (59.9..60.3).contains(&mm(s.fed - before)),
                "{}",
                mm(s.fed - before)
            );
        }
    }

    #[test]
    fn a_fill_that_keeps_draining_back_to_rest_ends_too() {
        let mut s = Sim::new();
        s.automatic();
        // The buffer gains 4 mm, then loses it again, and never reaches 5 pulses.
        s.printer = |ms| if ms % 400 < 200 { 0.0 } else { 0.045 };
        s.run_until_rest();
        let before = s.fed;
        s.run(60_000);
        assert_eq!(s.gave_up(), Some(Problem::NotFilling));
        assert!(
            (59.9..60.3).contains(&mm(s.fed - before)),
            "{}",
            mm(s.fed - before)
        );
    }

    #[test]
    fn a_buffer_that_springs_back_three_times_ends_it() {
        let mut s = Sim::new();
        s.automatic();
        s.holds = false;
        s.run(60_000);
        assert_eq!(s.gave_up(), Some(Problem::NotHolding));
        assert_eq!(s.feeder.action(), Action::Off);
    }

    /// Filament parked, and Load pressed.
    fn loading(tube: f64, drag: bool) -> Sim {
        let mut s = Sim::new();
        s.tube = tube;
        s.drag = drag;
        s.insert();
        s.run(2_000);
        s.press(Button::Load);
        s
    }

    #[test]
    fn drag_in_the_tube_is_not_taken_for_the_extruder() {
        let mut s = loading(800.0, true);
        s.run_until_state(State::Automatic);
        assert!(s.tip >= 800.0, "{}", s.tip);
        s.run(10_000);
        assert_eq!((s.gave_up(), s.feeder.state()), (None, State::Automatic));
    }

    #[test]
    fn drag_does_not_extend_the_two_metres() {
        let mut s = loading(3_000.0, true);
        s.run_until_state(State::Ready);
        assert_eq!(s.gave_up(), Some(Problem::ExtruderNotReached));
        assert!((2_000.0..2_010.0).contains(&mm(s.fed)), "{}", mm(s.fed));
    }

    #[test]
    fn loading_ends_only_once_the_buffer_stays_full() {
        let mut s = loading(500.0, false);
        s.run_until_action(Action::Hold);
        s.run(499);
        assert_eq!(s.feeder.state(), State::Loading);
        s.run(1);
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Automatic, Action::Hold)
        );
    }

    #[test]
    fn an_unreachable_extruder_ends_loading_after_two_metres() {
        let mut s = Sim::new();
        s.tube = 3_000.0;
        s.insert();
        s.run(2_000);
        s.press(Button::Load);
        s.run(120_000);
        assert_eq!(s.gave_up(), Some(Problem::ExtruderNotReached));
        assert!((2_000.0..2_010.0).contains(&mm(s.fed)), "{}", mm(s.fed));
    }

    #[test]
    fn an_empty_spool_is_fed_out_and_reported() {
        for left_behind_gear in [40.0, 47.0] {
            // the end passes at different points of a fill
            let mut s = Sim::new();
            s.automatic();
            s.printer = |_| 0.005;
            s.tail = -left_behind_gear;
            s.run(60_000);
            assert!(s.has(Note::SpoolEmpty));
            assert_eq!(
                (s.feeder.state(), s.feeder.action()),
                (State::Empty, Action::Off)
            );
            assert!((10.0..10.6).contains(&s.tail), "{}", s.tail);
        }
    }

    #[test]
    fn a_spool_that_ends_during_hold_is_fed_out_and_reported() {
        let mut s = Sim::new();
        s.automatic(); // idle printer, so it stays in Hold
        assert_eq!(s.feeder.action(), Action::Hold);
        let before = s.fed;
        s.tail = 0.0; // the end has just left the gear
        s.run(5_000);
        assert!(s.has(Note::SpoolEmpty));
        assert!(
            s.notes
                .iter()
                .any(|(_, note)| *note == Note::SpoolEmpty && note.beeps())
        );
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Empty, Action::Off)
        );
        assert!(
            (9.9..10.4).contains(&mm(s.fed - before)),
            "{}",
            mm(s.fed - before)
        );
    }

    #[test]
    fn filament_pushed_in_behind_the_old_end_keeps_feeding() {
        let mut s = Sim::new();
        s.automatic();
        s.printer = |_| 0.005;
        s.tail = -20.0;
        s.run_until_inlet1_empty();
        s.tail = -1.0e9;
        s.run(60_000);
        assert_eq!((s.gave_up(), s.feeder.state()), (None, State::Automatic));
        assert!(!s.has(Note::SpoolEmpty));
    }

    /// A feeder that keeps the end of the spool, which has just passed Inlet 1.
    fn held() -> Sim {
        let mut s = Sim::new();
        s.automatic();
        s.feeder.set_keep_end(true);
        s.printer = |_| 0.005;
        s.tail = -20.0;
        s.run_until_state(State::EndHeld);
        s.printer = |_| 0.0;
        s
    }

    fn held_and_off(s: &Sim) {
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::EndHeld, Action::Off)
        );
    }

    #[test]
    fn the_end_stays_in_the_gear() {
        for during_loading in [false, true] {
            let mut s = Sim::new();
            if during_loading {
                s.insert();
                s.run(2_000);
                s.press(Button::Load);
                s.feeder.set_keep_end(true);
                s.tail = -20.0;
                s.run_until_state(State::EndHeld);
            } else {
                s = held();
            }
            held_and_off(&s);
            assert!((-9.5..-8.0).contains(&s.tail), "{}", s.tail);
            assert!(s.has(Note::EndHeld) && Note::EndHeld.beeps());
            assert!(!s.has(Note::SpoolEmpty));
            s.run(60_000);
            held_and_off(&s);
        }
    }

    #[test]
    fn retract_does_nothing_until_the_printer_has_unloaded() {
        let mut s = held();
        let pulled = s.pulled;
        s.press(Button::Retract);
        held_and_off(&s);
        assert_eq!(s.pulled, pulled);
        assert!(s.has(Note::HeldByPrinter));
    }

    #[test]
    fn retract_pulls_the_unloaded_remnant_out() {
        let mut s = held();
        s.tail = -40.0;
        s.run(5_000);
        held_and_off(&s); // Inlet 1 alone starts nothing
        s.press(Button::Retract);
        assert_eq!(s.feeder.state(), State::Unloading);
        s.run_until_state(State::Empty);
        assert!((-51.0..-49.0).contains(&s.tip), "{}", s.tip);
        assert_eq!(s.gave_up(), None);
    }

    #[test]
    fn a_remnant_that_will_not_come_out_is_reported() {
        let mut s = held();
        s.tail = -40.0;
        s.press(Button::Retract);
        s.run_until("stuck far up the tube", |s| s.tip < 300.0);
        s.grips = false;
        s.run_until_state(State::EndHeld);
        assert_eq!(s.gave_up(), Some(Problem::NotEjected));
        held_and_off(&s);
    }

    #[test]
    fn a_remnant_end_behind_the_gear_is_for_the_user_to_pull_out() {
        let mut s = held();
        s.tail = -40.0;
        s.lets_go = true;
        s.press(Button::Retract);
        s.run_until_state(State::Ready);
        assert!(s.has(Note::PullOut));
        assert_eq!(s.gave_up(), None);
    }

    #[test]
    fn load_pushes_the_end_into_the_tube() {
        let mut s = held();
        s.press(Button::Load);
        assert_eq!(s.feeder.state(), State::Loading);
        s.run_until_state(State::Empty);
        assert!((10.0..10.6).contains(&s.tail), "{}", s.tail);
        assert!(!s.has(Note::SpoolEmpty));
    }

    #[test]
    fn a_push_that_moves_nothing_gives_up() {
        let mut s = held();
        s.grips = false;
        let fed = s.fed;
        s.press(Button::Load);
        s.run_until_state(State::EndHeld);
        assert_eq!(s.gave_up(), Some(Problem::NotGripped));
        assert!(
            (50.0..50.4).contains(&mm(s.fed - fed)),
            "{}",
            mm(s.fed - fed)
        );
    }

    #[test]
    fn a_button_stops_a_move_and_the_end_stays_held() {
        for start in [Button::Load, Button::Retract] {
            let mut s = held();
            if matches!(start, Button::Retract) {
                s.tail = -40.0;
            }
            s.pressed[start as usize] = true;
            s.run(20);
            s.pressed[start as usize] = false;
            s.run(20);
            assert_ne!(s.feeder.action(), Action::Off);
            s.press(Button::Load);
            held_and_off(&s);
        }
    }

    #[test]
    fn a_motor_failure_keeps_the_end_held() {
        for start in [None, Some(Button::Load), Some(Button::Retract)] {
            let mut s = held();
            if let Some(start) = start {
                s.tail = -40.0 * f64::from(u8::from(matches!(start, Button::Retract))) - 9.0;
                s.pressed[start as usize] = true;
                s.run(20);
                s.pressed[start as usize] = false;
            }
            let sample = s.sample();
            let update = s.feeder.failed(s.now_ms, &sample, MoveError::Fault);
            assert!(
                update
                    .notes
                    .contains(&Note::GaveUp(Problem::Motor(MoveError::Fault)))
            );
            held_and_off(&s);
        }
    }

    #[test]
    fn an_end_gone_from_both_sensors_is_forgotten() {
        let mut s = held();
        s.tail = 20.0;
        s.run(499);
        held_and_off(&s);
        s.run(2);
        assert_eq!(s.feeder.state(), State::Empty);
    }

    #[test]
    fn no_refill_in_100_mm_stops_the_motor() {
        use crate::moonraker::PrintState;
        use crate::pause::Report;
        let mut s = Sim::new();
        s.automatic();
        let report = |used_mm| {
            Some(Report {
                state: PrintState::Printing,
                used_mm,
            })
        };
        s.feeder.set_printer_report(report(200.0));
        s.run(1);
        s.feeder.set_printer_report(report(299.9));
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.feeder.set_printer_report(report(300.0));
        s.run(1);
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Ready, Action::Off)
        );
        assert_eq!(s.gave_up(), Some(Problem::NoFeed));
    }

    #[test]
    fn no_feed_baseline_resets_after_disconnect_pause_and_counter_reset() {
        use crate::moonraker::PrintState::{Paused, Printing};
        use crate::pause::Report;
        let mut s = Sim::new();
        s.automatic();
        let report = |state, used_mm| Some(Report { state, used_mm });
        s.feeder.set_printer_report(report(Printing, 100.0));
        s.run(1);
        s.feeder.set_printer_report(report(Printing, 190.0));
        s.run(1);
        s.feeder.set_printer_report(None);
        s.run(1);
        s.feeder.set_printer_report(report(Printing, 200.0));
        s.run(1);
        s.feeder.set_printer_report(report(Paused, 290.0));
        s.run(1);
        s.feeder.set_printer_report(report(Printing, 290.0));
        s.run(1);
        s.feeder.set_printer_report(report(Printing, 20.0));
        s.run(1);
        s.feeder.set_printer_report(report(Printing, 119.9));
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.feeder.set_printer_report(report(Printing, 120.0));
        s.run(1);
        assert_eq!(s.gave_up(), Some(Problem::NoFeed));
    }

    #[test]
    fn a_completed_refill_resets_no_feed_count() {
        use crate::moonraker::PrintState;
        use crate::pause::Report;
        let mut s = Sim::new();
        s.automatic();
        let report = |used_mm| {
            Some(Report {
                state: PrintState::Printing,
                used_mm,
            })
        };
        s.feeder.set_printer_report(report(0.0));
        s.run(1);
        s.feeder.set_printer_report(report(90.0));
        s.run(1);
        s.printer = |_| 0.01;
        s.run_until("completed refill", |s| s.feeder.refills > 0);
        s.printer = |_| 0.0;
        s.feeder.set_printer_report(report(189.9));
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.feeder.set_printer_report(report(190.0));
        s.run(1);
        assert_eq!(s.gave_up(), Some(Problem::NoFeed));
    }

    #[test]
    fn no_feed_measurement_does_not_survive_manual_stop_or_printer_change() {
        use crate::moonraker::PrintState;
        use crate::pause::Report;
        let mut s = Sim::new();
        s.automatic();
        let report = |used_mm| {
            Some(Report {
                state: PrintState::Printing,
                used_mm,
            })
        };
        s.feeder.set_printer_report(report(0.0));
        s.run(1);
        s.feeder.set_printer_report(report(90.0));
        s.run(1);
        s.feeder.forget_printer();
        s.feeder.set_printer_report(report(1000.0));
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.press(Button::Load);
        s.feeder.set_printer_report(report(1200.0));
        s.run(1);
        assert_eq!(s.gave_up(), None);
        assert_eq!(s.feeder.state(), State::Ready);
    }

    /// Automatic feeding during a print.
    fn printing() -> Sim {
        let mut s = Sim::new();
        s.feeder.set_printing(Some(true));
        s.automatic();
        s
    }

    fn print_goes(s: &mut Sim, printing: bool) {
        s.feeder.set_printing(Some(printing));
        s.run(10);
    }

    #[test]
    fn the_motor_lets_go_when_the_print_stops_and_takes_hold_when_it_goes_on() {
        let mut s = printing();
        print_goes(&mut s, false);
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Ready, Action::Off)
        );
        assert_eq!(s.gave_up(), None);
        print_goes(&mut s, true);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.printer = |_| 0.005;
        s.run(60_000);
        assert_eq!((s.gave_up(), s.feeder.state()), (None, State::Automatic));
    }

    #[test]
    fn only_a_change_of_the_print_counts() {
        let mut s = Sim::new();
        s.feeder.set_printing(Some(false));
        s.automatic(); // loaded while the printer is idle
        s.run(1_000);
        assert_eq!(s.feeder.state(), State::Automatic);
        let mut s = printing();
        s.feeder.set_printing(None); // unreachable
        s.run(1_000);
        assert_eq!(s.feeder.state(), State::Automatic);
    }

    #[test]
    fn filament_the_user_stopped_stays_let_go() {
        let mut s = printing();
        s.press(Button::Load);
        print_goes(&mut s, false);
        print_goes(&mut s, true);
        assert_eq!(s.feeder.state(), State::Ready);
    }

    #[test]
    fn retract_after_letting_go() {
        // Refused: the feeder still takes hold again.
        let mut s = printing();
        print_goes(&mut s, false);
        s.gripped = true;
        s.press(Button::Retract);
        s.run(20_000);
        assert!(s.has(Note::HeldByPrinter));
        print_goes(&mut s, true);
        assert_eq!(s.feeder.state(), State::Automatic);

        // Done: there is nothing to take hold of.
        let mut s = printing();
        print_goes(&mut s, false);
        s.press(Button::Retract);
        s.run_until_state(State::Empty);
        print_goes(&mut s, true);
        assert_eq!(s.feeder.state(), State::Empty);
    }

    #[test]
    fn load_stops_automatic_in_fill_and_in_hold() {
        for action in [Action::Feed, Action::Hold] {
            let mut s = Sim::new();
            s.automatic();
            s.printer = |_| 0.005;
            s.run_until_action(action);
            s.press(Button::Load);
            assert_eq!(
                (s.feeder.state(), s.feeder.action()),
                (State::Ready, Action::Off)
            );
            s.run(10_000);
            assert_eq!(s.feeder.state(), State::Ready);
        }
    }

    #[test]
    fn retract_brings_free_filament_out_and_leaves_it_out() {
        let mut s = Sim::new();
        s.automatic();
        s.tube = 1.0e9; // the printer has let go
        s.press(Button::Retract);
        s.run(60_000);
        assert_eq!((s.feeder.state(), s.gave_up()), (State::Empty, None));
        assert!(s.tip < -9.0 && s.tip > -10.0, "{}", s.tip);
        s.tip = -8.9; // flickers at the inlet
        s.run(300);
        s.tip = -9.1;
        s.run(5_000);
        assert_eq!(s.feeder.state(), State::Empty);
    }

    #[test]
    fn held_filament_returns_to_where_retract_was_pressed() {
        let mut s = Sim::new();
        s.automatic();
        s.gripped = true;
        s.press(Button::Retract);
        s.run(20_000);
        assert!(s.has(Note::HeldByPrinter));
        assert_eq!(s.feeder.state(), State::Automatic);

        s.press(Button::Load);
        s.notes.clear();
        s.press(Button::Retract);
        s.run(20_000);
        assert!(s.has(Note::HeldByPrinter));
        assert!(!s.has(Note::Entered(State::Automatic)));
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Ready, Action::Off)
        );
    }

    #[test]
    fn filament_resting_at_the_idle_extruder_gear_is_not_held() {
        let mut s = loading(500.0, false);
        s.run_until_state(State::Automatic);
        s.press(Button::Load); // stop, as after a print
        s.tip = 498.0; // unloaded at the printer: just clear of its gear
        s.press(Button::Retract);
        s.run_until_state(State::Empty);
        assert!(!s.has(Note::HeldByPrinter));
        assert_eq!(s.gave_up(), None);
    }

    #[test]
    fn drag_is_not_taken_for_a_grip() {
        let mut s = loading(800.0, true);
        s.run_until_state(State::Automatic);
        s.press(Button::Load);
        s.tip = 600.0;
        s.press(Button::Retract);
        s.run_until_state(State::Empty);
        assert!(!s.has(Note::HeldByPrinter));
    }

    #[test]
    fn a_grip_is_reported_only_once_the_buffer_stays_pushed() {
        let mut s = loading(500.0, false);
        s.run_until_state(State::Automatic);
        s.press(Button::Load);
        s.gripped = true;
        s.press(Button::Retract);
        s.run_until_action(Action::Hold);
        s.run(499);
        assert_eq!(s.feeder.state(), State::Unloading);
        s.run(1);
        assert_eq!(s.feeder.state(), State::Ready);
        assert!(s.has(Note::HeldByPrinter));
    }

    #[test]
    fn an_end_behind_the_gear_is_for_the_user_to_pull_out() {
        let mut s = Sim::new();
        s.lets_go = true;
        s.insert();
        s.run(2_000);
        s.press(Button::Retract);
        s.run_until_state(State::Ready);
        assert!(s.has(Note::PullOut) && Note::PullOut.beeps());
        assert_eq!((s.gave_up(), s.feeder.action()), (None, Action::Off));
        // Nothing grabs it again, and once it is out the feeder is empty.
        s.run(10_000);
        assert_eq!(s.feeder.state(), State::Ready);
        s.tip = -100.0;
        s.run(10);
        assert_eq!(s.feeder.state(), State::Empty);
    }

    #[test]
    fn unloading_has_limits() {
        // Never gripped: 15 mm pulled and 10 pushed to test, then at most 50 mm pulled.
        let mut s = Sim::new();
        s.grips = false;
        s.insert();
        s.run(4_000);
        s.notes.clear();
        s.press(Button::Retract);
        s.run(200_000);
        assert!(s.has(Note::PullOut));
        assert!((64.9..65.5).contains(&mm(s.pulled)), "{}", mm(s.pulled));

        // Gripped, but it never comes out.
        let mut s = Sim::new();
        s.insert();
        s.run(2_000);
        s.tip = 9_000.0;
        s.tube = 1.0e9;
        s.press(Button::Retract);
        s.run(200_000);
        assert_eq!(s.gave_up(), Some(Problem::NotEjected));
        assert!(
            (2_514.0..2_516.0).contains(&mm(s.pulled)),
            "{}",
            mm(s.pulled)
        );

        // The buffer does not come back to rest.
        let mut s = Sim::new();
        s.automatic();
        s.grips = false;
        s.stuck_buffer = true;
        s.press(Button::Retract);
        s.run(20_000);
        assert_eq!(s.gave_up(), Some(Problem::BufferStuck));
        assert!((29.9..30.3).contains(&mm(s.pulled)), "{}", mm(s.pulled));
    }

    #[test]
    fn any_button_stops_a_move() {
        for button in [Button::Load, Button::Retract] {
            for state in [State::Parking, State::Loading, State::Unloading] {
                let mut s = Sim::new();
                s.tube = 1_000.0;
                s.insert();
                if state != State::Parking {
                    s.run(2_000);
                    s.press(if state == State::Loading {
                        Button::Load
                    } else {
                        Button::Retract
                    });
                }
                s.run_until_state(state);
                s.press(button);
                assert_eq!(
                    (s.feeder.state(), s.feeder.action()),
                    (State::Ready, Action::Off)
                );
            }
        }
    }

    #[test]
    fn held_or_double_buttons_start_nothing() {
        let mut s = Sim::new();
        s.insert();
        s.pressed = [true, false];
        s.feeder = Feeder::new(&s.sample());
        s.run(5_000);
        s.pressed = [false, false];
        s.run(100);
        s.pressed = [true, true];
        s.run(5_000);
        assert_eq!((s.feeder.state(), s.fed, s.pulled), (State::Ready, 0, 0));
    }

    #[test]
    fn load_is_ignored_while_the_buffer_is_away_from_rest() {
        let mut s = Sim::new();
        s.insert();
        s.run(2_000);
        s.stuck_buffer = true;
        s.buffer = 5.0;
        s.press(Button::Load);
        assert!(s.has(Note::LoadIgnored));
        assert_eq!(s.feeder.state(), State::Ready);
    }

    #[test]
    fn a_motor_problem_ends_automatic_with_a_beep() {
        let mut s = Sim::new();
        s.automatic();
        let sample = s.sample();
        let notes = s
            .feeder
            .failed(s.now_ms, &sample, MoveError::NotAnswering)
            .notes;
        let problem = Problem::Motor(MoveError::NotAnswering);
        assert!(matches!(notes[0], Note::Fed { .. }));
        assert_eq!(
            notes[1..],
            [Note::GaveUp(problem), Note::Entered(State::Ready)]
        );
        assert!(notes[1].beeps() && !notes[2].beeps());
        assert_eq!(s.feeder.action(), Action::Off);
    }

    #[test]
    fn a_press_on_a_sleeping_display_changes_nothing() {
        for pressed in [[true, false], [false, true], [true, true]] {
            for state in [
                State::Parking,
                State::Ready,
                State::Loading,
                State::Automatic,
                State::Unloading,
            ] {
                let mut s = Sim::new();
                s.tube = 1_000.0;
                s.insert();
                if !matches!(state, State::Parking | State::Ready) {
                    s.run(2_000);
                    s.press(if state == State::Unloading {
                        Button::Retract
                    } else {
                        Button::Load
                    });
                }
                s.run_until_state(state);
                s.run(100);
                s.awake = false;
                s.pressed = pressed;
                s.run(100);
                s.pressed = [false, false];
                s.run(20);
                assert_eq!((s.presses > 0, s.feeder.state()), (true, state));
            }
        }
    }

    #[test]
    fn the_press_after_waking_acts() {
        let mut s = Sim::new();
        s.automatic();
        s.awake = false;
        s.press(Button::Load);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.awake = true;
        s.press(Button::Load);
        assert_eq!(s.feeder.state(), State::Ready);
    }

    #[test]
    fn a_press_is_reported_once_even_if_it_only_wakes() {
        let mut s = Sim::new();
        s.insert();
        s.run(2_000);
        s.awake = false;
        s.pressed = [true, false];
        s.run(5_000); // held for a long time
        s.pressed = [false, false];
        s.run(100);
        assert_eq!((s.presses, s.feeder.state()), (1, State::Ready));
        s.awake = true;
        s.press(Button::Load);
        assert_eq!((s.presses, s.feeder.state()), (2, State::Loading));
    }

    #[test]
    fn the_buffer_estimate_follows_holds_and_fills() {
        let mut s = Sim::new();
        s.automatic();
        s.printer = |_| 0.005;
        let mut seen = vec![s.feeder.buffer()];
        for _ in 0..3_000 {
            s.run(1);
            if seen.last() != Some(&s.feeder.buffer()) {
                seen.push(s.feeder.buffer());
            }
        }
        assert_eq!(seen[..11], [5, 4, 3, 2, 1, 0, 1, 2, 3, 4, 5]);
    }
    #[test]
    fn cold_idle_timeout_requires_known_status_and_resumes_on_heat() {
        let mut s = Sim::new();
        s.automatic();
        s.feeder.set_cold_release(Some(false), Some(1));
        s.run(1);
        s.now_ms += 60_000;
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.feeder.set_printer_report(Some(Report {
            state: PrintState::NoPrint,
            used_mm: 0.0,
        }));
        s.run(1);
        s.now_ms += 59_998;
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.run(1);
        assert_eq!(s.feeder.state(), State::Ready);
        s.feeder.set_cold_release(Some(true), Some(1));
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
    }

    #[test]
    fn waking_screen_does_not_cancel_regrip_after_cold_release() {
        let mut s = Sim::new();
        s.automatic();
        s.feeder.set_printer_report(Some(Report {
            state: PrintState::NoPrint,
            used_mm: 0.0,
        }));
        s.feeder.set_cold_release(Some(false), Some(1));
        s.run(1);
        s.now_ms += 60_000;
        s.run(1);
        assert_eq!(s.feeder.state(), State::Ready);
        s.awake = false;
        s.press(Button::Load);
        s.awake = true;
        assert_eq!(s.feeder.state(), State::Ready);
        s.feeder.set_cold_release(Some(true), Some(1));
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
    }

    #[test]
    fn the_bench_test_stops_the_feeder_without_a_pause() {
        use crate::bench::NoFeedTest;
        use crate::pause::PauseGuard;
        use crate::settings::SpoolEnd;
        let idle = Some(Report {
            state: PrintState::NoPrint,
            used_mm: 0.0,
        });
        let mut s = Sim::new();
        s.automatic();
        let (mut test, mut guard) = (NoFeedTest::default(), PauseGuard::new(false));
        for tick in 0..5 {
            guard.printer(idle);
            let automatic = s.feeder.state() == State::Automatic;
            s.feeder
                .set_printer_report(test.report(tick == 0, idle, automatic));
            let before = s.notes.len();
            s.run(1);
            let notes: Vec<Note> = s.notes[before..].iter().map(|(_, n)| *n).collect();
            guard.feeder(true, false, &notes, SpoolEnd::AtOnce);
            assert!(!guard.due());
        }
        assert_eq!(s.gave_up(), Some(Problem::NoFeed));
        assert_eq!(
            (s.feeder.state(), s.feeder.action()),
            (State::Ready, Action::Off)
        );
    }

    #[test]
    fn the_bench_test_needs_an_idle_printer_and_automatic_feeding() {
        use crate::bench::NoFeedTest;
        let report = |state| {
            Some(Report {
                state,
                used_mm: 7.0,
            })
        };
        let idle = report(PrintState::NoPrint);
        let (printing, paused) = (report(PrintState::Printing), report(PrintState::Paused));
        for real in [None, printing, paused] {
            assert_eq!(NoFeedTest::default().report(true, real, true), real);
        }
        assert_eq!(NoFeedTest::default().report(true, idle, false), idle);
        // A run that loses its conditions is over, and does not come back by itself.
        let mut test = NoFeedTest::default();
        assert_ne!(test.report(true, idle, true), idle);
        assert_eq!(test.report(false, printing, true), printing);
        assert_eq!(test.report(false, idle, true), idle);
        // It also ends on its own.
        let mut test = NoFeedTest::default();
        test.report(true, idle, true);
        assert_ne!(test.report(false, idle, true), idle);
        assert_eq!(test.report(false, idle, true), idle);
    }

    /// Automatic feeding with "refill only when heated" on, then 1 s of a printer that takes filament.
    fn drawn_from(warm: Option<bool>, heated_only: bool) -> Sim {
        let mut s = Sim::new();
        s.automatic();
        s.feeder.set_cold_release(warm, None);
        s.feeder.set_heated_only(heated_only);
        s.printer = |_| 0.02;
        s.run(3_000);
        s
    }

    #[test]
    fn a_cold_nozzle_is_not_refilled_if_the_user_wants_that() {
        let mut s = drawn_from(Some(false), true);
        assert_eq!(
            (s.feeder.state(), s.feeder.action(), s.buffer < 0.1),
            (State::Automatic, Action::Hold, true)
        );
        assert_eq!(s.gave_up(), None);
        // It refills as soon as the nozzle is heated.
        s.printer = |_| 0.0;
        s.feeder.set_cold_release(Some(true), None);
        s.run(3_000);
        assert!(s.buffer > 1.0, "{}", s.buffer);
    }

    #[test]
    fn a_hot_or_unknown_nozzle_and_the_default_are_refilled() {
        for (warm, heated_only) in [(Some(true), true), (None, true), (Some(false), false)] {
            let mut s = drawn_from(warm, heated_only);
            s.printer = |_| 0.0;
            s.run(3_000);
            assert!(s.buffer > 1.0, "{warm:?} {heated_only}: {}", s.buffer);
        }
    }

    #[test]
    fn load_works_with_a_cold_nozzle() {
        let mut s = Sim::new();
        s.feeder.set_cold_release(Some(false), None);
        s.feeder.set_heated_only(true);
        s.automatic();
        assert_eq!(s.gave_up(), None);
        assert!(s.tip >= s.tube);
    }

    #[test]
    fn disabled_timeout_never_releases() {
        let mut s = Sim::new();
        s.automatic();
        s.feeder.set_printer_report(Some(Report {
            state: PrintState::NoPrint,
            used_mm: 0.0,
        }));
        s.feeder.set_cold_release(Some(false), None);
        s.run(1);
        s.now_ms += 3_600_000;
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
    }
    #[test]
    fn waking_the_display_does_not_put_off_the_cold_release() {
        let mut s = Sim::new();
        s.automatic();
        s.feeder.set_printer_report(Some(Report {
            state: PrintState::NoPrint,
            used_mm: 0.0,
        }));
        s.feeder.set_cold_release(Some(false), Some(1));
        s.run(1);
        s.now_ms += 40_000;
        s.awake = false;
        s.press(Button::Load);
        s.awake = true;
        assert_eq!(s.feeder.state(), State::Automatic);
        s.now_ms += 20_000;
        s.run(1);
        assert_eq!(s.feeder.state(), State::Ready);
    }

    #[test]
    fn cold_timer_restarts_after_activity_and_disconnect() {
        let mut s = Sim::new();
        s.automatic();
        let idle = Some(Report {
            state: PrintState::NoPrint,
            used_mm: 0.0,
        });
        s.feeder.set_printer_report(idle);
        s.feeder.set_cold_release(Some(false), Some(1));
        s.run(1);
        s.now_ms += 40_000;
        let mut sample = s.sample();
        sample.settled[Input::Outlet2 as usize] = match sample.settled[Input::Outlet2 as usize] {
            Level::High => Level::Low,
            Level::Low => Level::High,
        };
        s.feeder.update(s.now_ms, &sample, true);
        s.feeder.set_printer_report(None);
        s.run(1);
        s.now_ms += 60_000;
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
        s.feeder.set_printer_report(idle);
        s.run(1);
        s.now_ms += 60_000;
        s.run(1);
        assert_eq!(s.feeder.state(), State::Ready);
        s.feeder.set_printer_report(Some(Report {
            state: PrintState::Printing,
            used_mm: 0.0,
        }));
        s.run(1);
        assert_eq!(s.feeder.state(), State::Automatic);
    }
}
