//! Turns input and hub samples into the events to report.

use crate::hub::HubReading;
use crate::input::{Debouncer, Input, Level};
use crate::report::{Event, EventKind};

/// Hub samples that make one average.
const HUB_SAMPLES: u8 = 10;

/// Change since the last printed hub reading that is reported even within one state.
const HUB_STEP_MV: u16 = 25;

/// The events of one tick: at most one change per input, one hub line and one snapshot.
pub type Events = heapless::Vec<Event, { Input::COUNT + 2 }>;

/// The hub averages that reporting depends on.
#[derive(Debug, Clone, Copy)]
struct HubHistory {
    latest: HubReading,
    printed: HubReading,
}

/// Debounces the inputs, averages the hub line and decides what to report.
#[derive(Debug, Clone)]
pub struct Watcher {
    debouncers: [Debouncer; Input::COUNT],
    hub_sum: u32,
    hub_samples: u8,
    /// `None` until the first average, before which nothing is reported.
    hub: Option<HubHistory>,
}

impl Watcher {
    /// Starts with `levels` taken as already settled, so they raise no change events.
    pub fn new(levels: [Level; Input::COUNT]) -> Watcher {
        Watcher {
            debouncers: core::array::from_fn(|i| {
                Debouncer::new(levels[i], Input::ALL[i].hold_ms())
            }),
            hub_sum: 0,
            hub_samples: 0,
            hub: None,
        }
    }

    /// Feeds the samples taken at `now_ms` and returns what to report.
    ///
    /// `levels` is in the order of [`Input::ALL`]; `hub_raw` is `Some` when the hub was sampled.
    pub fn tick(
        &mut self,
        now_ms: u64,
        levels: [Level; Input::COUNT],
        hub_raw: Option<u16>,
    ) -> Events {
        let mut events = Events::new();
        let mut button_pressed = false;
        for ((input, debouncer), sample) in
            Input::ALL.into_iter().zip(&mut self.debouncers).zip(levels)
        {
            if let Some(level) = debouncer.update(now_ms, sample) {
                button_pressed |= input.is_button() && level == Level::Low;
                push(&mut events, now_ms, EventKind::Changed(input, level));
            }
        }

        let average = hub_raw.and_then(|raw| self.add_hub_sample(raw));
        let Some(hub) = &mut self.hub else {
            // Changes before the first average are left to the first snapshot.
            events.clear();
            if let Some(latest) = average {
                self.hub = Some(HubHistory {
                    latest,
                    printed: latest,
                });
                push(&mut events, now_ms, self.snapshot(latest));
            }
            return events;
        };

        if let Some(latest) = average {
            hub.latest = latest;
            if latest.state() != hub.printed.state()
                || latest.millivolts().abs_diff(hub.printed.millivolts()) >= HUB_STEP_MV
            {
                hub.printed = latest;
                push(&mut events, now_ms, EventKind::Hub(latest));
            }
        }
        // Pressing Load or Retract is how the user asks for a reading of every input.
        if button_pressed && let Some(snapshot) = self.resync(now_ms) {
            push(&mut events, snapshot.at_ms, snapshot.kind);
        }
        events
    }

    /// A snapshot of the current state, or `None` before the first hub average.
    ///
    /// It counts as printed, so later hub changes are measured from it.
    pub fn resync(&mut self, now_ms: u64) -> Option<Event> {
        let hub = self.hub.as_mut()?;
        hub.printed = hub.latest;
        let latest = hub.latest;
        Some(Event {
            at_ms: now_ms,
            kind: self.snapshot(latest),
        })
    }

    fn snapshot(&self, hub: HubReading) -> EventKind {
        EventKind::Snapshot {
            levels: core::array::from_fn(|i| self.debouncers[i].level()),
            hub,
        }
    }

    /// Collects one hub sample and returns the average once enough are in.
    fn add_hub_sample(&mut self, raw: u16) -> Option<HubReading> {
        self.hub_sum += u32::from(raw);
        self.hub_samples += 1;
        if self.hub_samples < HUB_SAMPLES {
            return None;
        }
        let count = u32::from(HUB_SAMPLES);
        let average = (self.hub_sum + count / 2) / count;
        self.hub_sum = 0;
        self.hub_samples = 0;
        Some(HubReading {
            raw: average as u16,
        })
    }
}

fn push(events: &mut Events, at_ms: u64, kind: EventKind) {
    // Cannot fail: `Events` holds the most that one tick produces.
    let _ = events.push(Event { at_ms, kind });
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: [Level; Input::COUNT] = {
        use Level::*;
        [Low, Low, High, Low, High, High, High, High]
    };

    /// Runs ticks from `from` up to but not including `to`, sampling the hub every 10 ms.
    fn run(
        w: &mut Watcher,
        from: u64,
        to: u64,
        levels: [Level; Input::COUNT],
        raw: u16,
    ) -> Vec<Event> {
        (from..to)
            .flat_map(|t| w.tick(t, levels, (t % 10 == 0).then_some(raw)))
            .collect()
    }

    fn with(changes: &[(Input, Level)]) -> [Level; Input::COUNT] {
        let mut levels = IDLE;
        for (input, level) in changes {
            levels[*input as usize] = *level;
        }
        levels
    }

    /// A watcher that has printed its first snapshot with the hub at `raw`; the next tick is 101.
    fn started(raw: u16) -> Watcher {
        let mut w = Watcher::new(IDLE);
        let events = run(&mut w, 1, 101, IDLE, raw);
        let kind = EventKind::Snapshot {
            levels: IDLE,
            hub: HubReading { raw },
        };
        assert_eq!(events, [Event { at_ms: 100, kind }]);
        w
    }

    #[test]
    fn first_output_is_one_snapshot() {
        started(2866);
    }

    #[test]
    fn button_held_at_start_is_in_the_snapshot_and_reports_only_its_release() {
        let held = with(&[(Input::Load, Level::Low)]);
        let mut w = Watcher::new(held);
        let first = run(&mut w, 1, 101, held, 2866);
        let kind = EventKind::Snapshot {
            levels: held,
            hub: HubReading { raw: 2866 },
        };
        assert_eq!(first, [Event { at_ms: 100, kind }]);
        let next = run(&mut w, 101, 201, IDLE, 2866);
        assert_eq!(
            next,
            [Event {
                at_ms: 131,
                kind: EventKind::Changed(Input::Load, Level::High)
            }]
        );
    }

    #[test]
    fn changes_before_the_first_average_appear_only_in_the_snapshot() {
        let levels = with(&[(Input::Inlet1, Level::High), (Input::Load, Level::Low)]);
        let mut w = Watcher::new(IDLE);
        let kind = EventKind::Snapshot {
            levels,
            hub: HubReading { raw: 2866 },
        };
        assert_eq!(
            run(&mut w, 1, 101, levels, 2866),
            [Event { at_ms: 100, kind }]
        );
    }

    #[test]
    fn hub_line_comes_before_the_snapshot_in_one_tick() {
        let mut w = started(2866);
        assert_eq!(run(&mut w, 101, 170, IDLE, 2047), []);
        let pressed = with(&[(Input::Load, Level::Low)]);
        let hub = HubReading { raw: 2047 };
        assert_eq!(
            run(&mut w, 170, 201, pressed, 2047),
            [
                Event {
                    at_ms: 200,
                    kind: EventKind::Changed(Input::Load, Level::Low)
                },
                Event {
                    at_ms: 200,
                    kind: EventKind::Hub(hub)
                },
                Event {
                    at_ms: 200,
                    kind: EventKind::Snapshot {
                        levels: pressed,
                        hub
                    }
                },
            ]
        );
    }

    #[test]
    fn inputs_changing_together_are_all_reported() {
        let mut w = started(2866);
        let levels = with(&[(Input::Inlet1, Level::High), (Input::Outlet1, Level::Low)]);
        assert_eq!(
            run(&mut w, 101, 151, levels, 2866),
            [
                Event {
                    at_ms: 106,
                    kind: EventKind::Changed(Input::Inlet1, Level::High)
                },
                Event {
                    at_ms: 106,
                    kind: EventKind::Changed(Input::Outlet1, Level::Low)
                },
            ]
        );
    }

    #[test]
    fn pressing_a_button_adds_a_snapshot() {
        let mut w = started(2866);
        let levels = with(&[(Input::Retract, Level::Low)]);
        assert_eq!(
            run(&mut w, 101, 151, levels, 2866),
            [
                Event {
                    at_ms: 131,
                    kind: EventKind::Changed(Input::Retract, Level::Low)
                },
                Event {
                    at_ms: 131,
                    kind: EventKind::Snapshot {
                        levels,
                        hub: HubReading { raw: 2866 }
                    }
                },
            ]
        );
    }

    #[test]
    fn hub_reports_a_new_state_and_slow_drift() {
        let hub = |at_ms, raw| Event {
            at_ms,
            kind: EventKind::Hub(HubReading { raw }),
        };
        let mut w = started(2866); // 2310 mV
        assert_eq!(run(&mut w, 101, 201, IDLE, 2885), []); // 2325 mV
        assert_eq!(run(&mut w, 201, 301, IDLE, 2900), [hub(300, 2900)]); // 2337 mV
        assert_eq!(run(&mut w, 301, 401, IDLE, 2047), [hub(400, 2047)]); // main
        let mut w = started(2359); // 1901 mV, empty
        assert_eq!(run(&mut w, 101, 201, IDLE, 2355), [hub(200, 2355)]); // 1898 mV, main
    }

    #[test]
    fn hub_average_threshold_and_snapshot_baseline() {
        let mut w = started(2866); // 2310 mV
        assert_eq!(run(&mut w, 101, 201, IDLE, 2885), []); // 2325 mV
        let pressed = with(&[(Input::Load, Level::Low)]);
        let hub = HubReading { raw: 2885 };
        assert_eq!(
            run(&mut w, 201, 301, pressed, 2885),
            [
                Event {
                    at_ms: 231,
                    kind: EventKind::Changed(Input::Load, Level::Low)
                },
                Event {
                    at_ms: 231,
                    kind: EventKind::Snapshot {
                        levels: pressed,
                        hub
                    }
                },
            ]
        );
        assert_eq!(run(&mut w, 301, 401, pressed, 2900), []); // 12 mV above the snapshot
        assert_eq!(run(&mut w, 401, 500, pressed, 2915), []); // nine samples
        let events = w.tick(500, pressed, Some(2920));
        let kind = EventKind::Hub(HubReading { raw: 2916 }); // exactly 25 mV above the snapshot
        assert_eq!(events.as_slice(), [Event { at_ms: 500, kind }]);
    }

    #[test]
    fn resync_recovers_a_dropped_hub_event() {
        assert_eq!(Watcher::new(IDLE).resync(1), None);
        let mut w = started(2866);
        let dropped = run(&mut w, 101, 201, IDLE, 2047);
        assert_eq!(dropped.len(), 1);
        assert_eq!(run(&mut w, 201, 301, IDLE, 2066), []); // 15 mV above the dropped event
        let kind = EventKind::Snapshot {
            levels: IDLE,
            hub: HubReading { raw: 2066 },
        };
        assert_eq!(w.resync(301), Some(Event { at_ms: 301, kind }));
        assert_eq!(run(&mut w, 301, 401, IDLE, 2081), []); // 12 mV above the snapshot
    }
}
