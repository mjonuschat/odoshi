//! When a running print is to be paused.

use crate::feeder::{Note, State};
use crate::moonraker::PrintState;
use crate::settings::SpoolEnd;

/// Time until a refused pause is sent again.
const RETRY_MS: u64 = 5_000;

/// What the printer last said about its print.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    /// The state of the print.
    pub state: PrintState,
    /// Filament used by the print, in mm.
    pub used_mm: f64,
}

/// How the print fares that the feeder has let down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Print {
    /// The pause is on its way.
    Pausing,
    /// It is paused.
    Paused,
    /// It goes on without filament.
    NotPaused,
}

impl Print {
    /// What the display says.
    pub fn text(self) -> &'static str {
        match self {
            Print::Pausing => "Pausing print",
            Print::Paused => "Print paused",
            Print::NotPaused => "Print NOT paused",
        }
    }
}

/// Follows the printer and the feeder, and says when to send a pause.
#[derive(Debug, Clone)]
pub struct PauseGuard {
    /// What the printer said last, also if it cannot be reached now.
    last: Option<Report>,
    /// Whether it can be reached now.
    up: bool,
    /// A pause is owed.
    owed: bool,
    /// It has been sent and not answered.
    sent: bool,
    retry_at_ms: Option<u64>,
    /// The feeder has stopped supplying a print, and has not started again.
    let_down: bool,
    /// The last answer was a refusal.
    refused: bool,
    /// The pause was accepted, but the printer has not reported it yet.
    accepted: bool,
    inlet: bool,
    /// Filament used when Inlet 1 last became empty.
    used_at_end: Option<f64>,
    /// Where the length after a spool end counts from, and how long it is.
    countdown: Option<(f64, u16)>,
}

impl PauseGuard {
    /// Owes a pause at once if the feeder has restarted after a crash with filament in.
    pub fn new(crashed_with_filament: bool) -> PauseGuard {
        PauseGuard {
            last: None,
            up: false,
            owed: crashed_with_filament,
            sent: false,
            retry_at_ms: None,
            let_down: crashed_with_filament,
            refused: false,
            accepted: false,
            inlet: false,
            used_at_end: None,
            countdown: None,
        }
    }

    /// Takes in what the printer says, or `None` while it cannot be reached.
    pub fn printer(&mut self, report: Option<Report>) {
        self.up = report.is_some();
        let Some(report) = report else {
            // The request or its answer may be lost.
            self.sent = false;
            self.retry_at_ms = None;
            return;
        };
        self.last = Some(report);
        if report.state != PrintState::Printing {
            self.owed = false;
            self.accepted = false;
        }
        if report.state == PrintState::NoPrint {
            self.let_down = false;
        }
        if let Some((start, length)) = self.countdown {
            let used = report.used_mm - start;
            if report.state == PrintState::NoPrint || used < 0.0 {
                self.countdown = None;
            } else if report.state == PrintState::Printing && used >= f64::from(length) {
                self.countdown = None;
                self.owe();
            }
        }
    }

    /// The printer's address changed, so nothing known about it holds any more.
    pub fn forget(&mut self) {
        let inlet = self.inlet;
        *self = PauseGuard::new(false);
        self.inlet = inlet;
    }

    /// Whether the end of an empty spool is to stay in the gear.
    pub fn keep_end(&self, spool_end: SpoolEnd) -> bool {
        spool_end == SpoolEnd::AtOnce && self.print_known()
    }

    /// Whether the printer's last word was that a print is under way.
    fn print_known(&self) -> bool {
        self.last
            .is_some_and(|report| report.state != PrintState::NoPrint)
    }

    /// Takes in one update of the feeder.
    pub fn feeder(&mut self, inlet: bool, pressed: bool, notes: &[Note], spool_end: SpoolEnd) {
        if self.inlet && !inlet {
            self.used_at_end = self.last.map(|report| report.used_mm);
        }
        self.inlet = inlet;
        // A press means the user has taken over. A pause that is on its way cannot be recalled.
        if pressed && !self.sent {
            self.owed = false;
        }
        for &note in notes {
            match note {
                Note::GaveUp(_) => self.owe(),
                Note::EndHeld if self.print_known() => self.owe(),
                Note::SpoolEmpty if self.print_known() => match spool_end {
                    SpoolEnd::AtOnce => self.owe(),
                    SpoolEnd::After(length) => {
                        let start = self.used_at_end.or(self.last.map(|report| report.used_mm));
                        self.countdown = start.map(|start| (start, length));
                    }
                },
                Note::Entered(State::Loading | State::Automatic) => {
                    self.owed = false;
                    self.let_down = false;
                    self.countdown = None;
                }
                _ => {}
            }
        }
    }

    /// Owes a pause, unless the printer can be asked and is not printing.
    fn owe(&mut self) {
        let printing = self
            .last
            .is_some_and(|report| report.state == PrintState::Printing);
        if !self.up || printing {
            self.owed = true;
            self.let_down = true;
            self.refused = false;
            self.accepted = false;
        }
    }

    /// True once for each pause that is to be sent now.
    pub fn due(&mut self) -> bool {
        let due = self.owed && self.up && !self.sent && self.retry_at_ms.is_none();
        self.sent |= due;
        due
    }

    /// Takes in the printer's answer to the pause.
    pub fn answered(&mut self, ok: bool, now_ms: u64) {
        self.sent = false;
        self.refused = !ok;
        self.accepted = ok;
        if ok {
            self.owed = false;
        } else {
            self.retry_at_ms = Some(now_ms + RETRY_MS);
        }
    }

    /// How the print fares, or `None` if the feeder has not let one down.
    pub fn print(&self) -> Option<Print> {
        let last = self.last.filter(|_| self.let_down)?;
        match last.state {
            PrintState::NoPrint => None,
            PrintState::Paused => Some(Print::Paused),
            PrintState::Printing if self.accepted => Some(Print::Paused),
            PrintState::Printing if self.owed && self.up && !self.refused => Some(Print::Pausing),
            PrintState::Printing => Some(Print::NotPaused),
        }
    }

    /// Lets time pass.
    pub fn tick(&mut self, now_ms: u64) {
        if self.retry_at_ms.is_some_and(|at| now_ms >= at) {
            self.retry_at_ms = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeder::Problem;
    use crate::motion::MoveError;

    const AFTER: SpoolEnd = SpoolEnd::After(100);
    const STOP: Note = Note::GaveUp(Problem::NotFilling);

    fn report(state: PrintState, used_mm: f64) -> Option<Report> {
        Some(Report { state, used_mm })
    }

    fn printing(used_mm: f64) -> Option<Report> {
        report(PrintState::Printing, used_mm)
    }

    /// A guard that knows of a running print, with filament in.
    fn guard() -> PauseGuard {
        let mut guard = PauseGuard::new(false);
        guard.printer(printing(500.0));
        guard.feeder(true, false, &[], AFTER);
        assert!(!guard.due());
        guard
    }

    fn note(guard: &mut PauseGuard, note: Note, spool_end: SpoolEnd) {
        guard.feeder(true, false, &[note], spool_end);
    }

    /// Inlet 1 becomes empty, and later the end leaves the gear.
    fn spool_ends(guard: &mut PauseGuard, spool_end: SpoolEnd) {
        guard.feeder(false, false, &[], spool_end);
        guard.feeder(false, false, &[Note::SpoolEmpty], spool_end);
    }

    #[test]
    fn every_stop_pauses_once() {
        for problem in [
            Problem::NotGripped,
            Problem::ExtruderNotReached,
            Problem::NotFilling,
            Problem::NotHolding,
            Problem::BufferStuck,
            Problem::NotEjected,
            Problem::Motor(MoveError::Fault),
            Problem::Motor(MoveError::NotAnswering),
            Problem::Motor(MoveError::StaleInputs),
        ] {
            let mut guard = guard();
            note(&mut guard, Note::GaveUp(problem), AFTER);
            assert!(guard.due(), "{problem:?}");
            assert!(!guard.due());
            guard.answered(true, 0);
            guard.tick(60_000);
            assert!(!guard.due());
        }
    }

    #[test]
    fn nothing_is_paused_that_does_not_print() {
        for state in [PrintState::Paused, PrintState::NoPrint] {
            let mut guard = guard();
            guard.printer(report(state, 500.0));
            note(&mut guard, STOP, AFTER);
            guard.printer(printing(0.0));
            assert!(!guard.due(), "{state:?}");
        }
        for harmless in [Note::HeldByPrinter, Note::LoadIgnored] {
            let mut guard = guard();
            note(&mut guard, harmless, SpoolEnd::AtOnce);
            assert!(!guard.due());
        }
    }

    #[test]
    fn a_restart_after_a_crash_pauses_once_connected() {
        let mut guard = PauseGuard::new(true);
        assert!(!guard.due());
        guard.printer(printing(10.0));
        assert!(guard.due());
        assert!(!PauseGuard::new(false).due());
    }

    #[test]
    fn a_stop_while_unreachable_pauses_on_return() {
        let mut guard = guard();
        guard.printer(None);
        note(&mut guard, STOP, AFTER);
        assert!(!guard.due());
        guard.printer(printing(600.0));
        assert!(guard.due());
    }

    #[test]
    fn no_pause_if_the_print_ended_meanwhile() {
        let mut guard = guard();
        guard.printer(None);
        note(&mut guard, STOP, AFTER);
        guard.printer(report(PrintState::NoPrint, 0.0));
        guard.printer(printing(0.0));
        assert!(!guard.due());
    }

    #[test]
    fn a_button_or_new_filament_ends_the_wish_to_pause() {
        for (pressed, notes) in [
            (true, &[][..]),
            (false, &[Note::Entered(State::Loading)][..]),
            (false, &[Note::Entered(State::Automatic)][..]),
        ] {
            let mut guard = guard();
            guard.printer(None);
            note(&mut guard, STOP, AFTER);
            guard.feeder(true, pressed, notes, AFTER);
            guard.printer(printing(600.0));
            assert!(!guard.due(), "{pressed} {notes:?}");
        }
        // Parking alone does not feed the printer.
        let mut guard = guard();
        guard.printer(None);
        note(&mut guard, STOP, AFTER);
        note(&mut guard, Note::Entered(State::Parking), AFTER);
        guard.printer(printing(600.0));
        assert!(guard.due());
    }

    #[test]
    fn a_held_end_pauses_at_once() {
        for spool_note in [Note::EndHeld, Note::SpoolEmpty] {
            let mut guard = guard();
            note(&mut guard, spool_note, SpoolEnd::AtOnce);
            assert!(guard.due(), "{spool_note:?}");
        }
    }

    #[test]
    fn the_end_is_kept_only_for_a_known_print() {
        let mut guard = PauseGuard::new(false);
        assert!(!guard.keep_end(SpoolEnd::AtOnce));
        for (state, keep) in [
            (PrintState::Printing, true),
            (PrintState::Paused, true),
            (PrintState::NoPrint, false),
        ] {
            guard.printer(report(state, 0.0));
            assert_eq!(guard.keep_end(SpoolEnd::AtOnce), keep);
            assert!(!guard.keep_end(AFTER));
            guard.printer(None);
            assert_eq!(guard.keep_end(SpoolEnd::AtOnce), keep, "unreachable");
        }
    }

    #[test]
    fn no_pause_for_a_spool_end_if_the_printer_was_never_reached() {
        for spool_end in [SpoolEnd::AtOnce, AFTER] {
            let mut guard = PauseGuard::new(false);
            guard.feeder(true, false, &[], spool_end);
            spool_ends(&mut guard, spool_end);
            guard.printer(printing(0.0));
            guard.printer(printing(5_000.0));
            assert!(!guard.due());
        }
    }

    #[test]
    fn a_length_counts_from_the_empty_inlet() {
        let mut guard = guard();
        guard.feeder(false, false, &[], AFTER);
        guard.printer(printing(530.0));
        guard.feeder(false, false, &[Note::SpoolEmpty], AFTER);
        guard.printer(printing(599.9));
        assert!(!guard.due());
        guard.printer(printing(600.0));
        assert!(guard.due());
    }

    #[test]
    fn a_stale_figure_makes_the_pause_come_early() {
        let mut guard = guard();
        guard.printer(None);
        spool_ends(&mut guard, AFTER);
        guard.printer(printing(600.0));
        assert!(guard.due());
    }

    #[test]
    fn nothing_counts_while_paused_and_a_new_print_ends_it() {
        let mut guard = guard();
        spool_ends(&mut guard, AFTER);
        guard.printer(report(PrintState::Paused, 550.0));
        guard.printer(printing(590.0));
        assert!(!guard.due());
        guard.printer(printing(600.0));
        assert!(guard.due());

        for over in [report(PrintState::NoPrint, 500.0), printing(2.0)] {
            let mut guard = self::guard();
            spool_ends(&mut guard, AFTER);
            guard.printer(over);
            guard.printer(printing(5_000.0));
            assert!(!guard.due(), "{over:?}");
        }
    }

    #[test]
    fn waking_the_screen_keeps_the_countdown() {
        let mut guard = guard();
        spool_ends(&mut guard, AFTER);
        guard.feeder(false, true, &[], AFTER);
        guard.printer(printing(600.0));
        assert!(guard.due());

        let mut guard = self::guard();
        spool_ends(&mut guard, AFTER);
        note(&mut guard, Note::Entered(State::Loading), AFTER);
        guard.printer(printing(5_000.0));
        assert!(!guard.due());
    }

    #[test]
    fn a_refused_pause_is_sent_again_after_five_seconds_and_never_twice_at_once() {
        let mut guard = guard();
        note(&mut guard, STOP, AFTER);
        assert!(guard.due());
        note(&mut guard, STOP, AFTER);
        assert!(!guard.due());
        guard.answered(false, 1_000);
        guard.tick(5_999);
        assert!(!guard.due());
        guard.tick(6_000);
        assert!(guard.due());
    }

    #[test]
    fn a_lost_connection_sends_it_again() {
        let mut guard = guard();
        note(&mut guard, STOP, AFTER);
        assert!(guard.due());
        guard.printer(None);
        guard.printer(printing(501.0));
        assert!(guard.due());
    }

    #[test]
    fn another_printer_starts_from_nothing() {
        let mut guard = guard();
        spool_ends(&mut guard, AFTER);
        guard.forget();
        assert!(!guard.keep_end(SpoolEnd::AtOnce));
        guard.printer(printing(5_000.0));
        assert!(!guard.due());
    }

    #[test]
    fn a_stop_tells_how_the_print_fares() {
        let mut guard = guard();
        assert_eq!(guard.print(), None);
        note(&mut guard, STOP, AFTER);
        assert_eq!(guard.print(), Some(Print::Pausing));
        assert!(guard.due());
        assert_eq!(guard.print(), Some(Print::Pausing));
        // The answer can come before the new state.
        guard.answered(true, 0);
        assert_eq!(guard.print(), Some(Print::Paused));
        guard.printer(report(PrintState::Paused, 500.0));
        assert_eq!(guard.print(), Some(Print::Paused));
        // Resumed at the printer while the feeder still stands.
        guard.printer(printing(501.0));
        assert_eq!(guard.print(), Some(Print::NotPaused));
        note(&mut guard, Note::Entered(State::Loading), AFTER);
        assert_eq!(guard.print(), None);
    }

    #[test]
    fn a_pause_that_does_not_get_through_is_told() {
        let mut refused = guard();
        note(&mut refused, STOP, AFTER);
        assert!(refused.due());
        refused.answered(false, 0);
        assert_eq!(refused.print(), Some(Print::NotPaused));
        // It stays so during the next try, until that works.
        refused.tick(RETRY_MS);
        assert!(refused.due());
        assert_eq!(refused.print(), Some(Print::NotPaused));
        refused.answered(true, RETRY_MS);
        assert_eq!(refused.print(), Some(Print::Paused));

        let mut unreachable = guard();
        unreachable.printer(None);
        note(&mut unreachable, STOP, AFTER);
        assert_eq!(unreachable.print(), Some(Print::NotPaused));
        unreachable.printer(printing(510.0));
        assert_eq!(unreachable.print(), Some(Print::Pausing));
    }

    #[test]
    fn without_a_print_that_was_let_down_there_is_nothing_to_tell() {
        for state in [PrintState::Paused, PrintState::NoPrint] {
            let mut guard = guard();
            guard.printer(report(state, 500.0));
            note(&mut guard, STOP, AFTER);
            assert_eq!(guard.print(), None, "{state:?}");
        }
        let mut never_seen = PauseGuard::new(false);
        note(&mut never_seen, STOP, AFTER);
        assert_eq!(never_seen.print(), None);
        let mut over = guard();
        note(&mut over, STOP, AFTER);
        over.printer(report(PrintState::NoPrint, 500.0));
        assert_eq!(over.print(), None);
    }

    #[test]
    fn a_print_that_may_go_on_for_a_length_is_told_of_only_afterwards() {
        let mut guard = guard();
        spool_ends(&mut guard, AFTER);
        assert_eq!(guard.print(), None);
        guard.printer(printing(5_000.0));
        assert_eq!(guard.print(), Some(Print::Pausing));
    }
}
