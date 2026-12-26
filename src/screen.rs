//! Decides what the display shows and when it sleeps.

use core::net::Ipv4Addr;

use crate::feeder::{Note, Problem, State, Update};
use crate::link::Link;
use crate::motion::MoveError;
use crate::pause::Print;
use crate::settings::PrinterLink;
use crate::setup::{JoinError, Name, SetupView};

/// Time without a press, a change of state, a new message, or activity in Wi-Fi setup after which the
/// display sleeps.
const SLEEP_AFTER_MS: u64 = 600_000;

/// How long automatic feeding is covered by the message that the printer holds the filament.
const HELD_MS: u64 = 30_000;

/// Failed checks in a row after which the motor counts as without power.
const MAX_FAILED_CHECKS: u8 = 2;

/// What the display shows, apart from its last line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// The state and the sensors.
    Status {
        /// The state in large letters.
        title: &'static str,
        /// Whether Inlet 1 sees filament.
        inlet: bool,
        /// Whether Inlet 2 sees filament.
        gear: bool,
        /// How full the buffer is, from 0 to 5.
        buffer: u8,
    },
    /// Filament is in and the motor off. Says what the buttons do, in place of the sensors.
    Ready,
    /// Something the user has to know, in place of the sensors.
    Message {
        /// What it is about, in large letters.
        title: &'static str,
        /// What happened and what to do. An unused line is empty.
        lines: [&'static str; 2],
    },
    /// Wi-Fi setup, which covers everything else.
    Setup(SetupView),
    /// New firmware is arriving.
    Updating {
        /// How much of it is there, from 0 to 100.
        percent: u8,
    },
}

/// The last line under `view`: how the print fares under a message, or else the connection. A
/// printer that cannot be reached is told, because then the feeder cannot pause a print.
pub fn last_line(
    view: &View,
    print: Option<Print>,
    printer: PrinterLink,
    link: &Link,
) -> heapless::String<16> {
    let mut line = heapless::String::new();
    match (view, print, link, printer) {
        (View::Message { .. }, Some(print), ..) => line.push_str(print.text()),
        (_, _, Link::Online(_), PrinterLink::Unreachable) => line.push_str("Printer offline"),
        _ => line.push_str(&link.line()),
    }
    .expect("the longest line has 16 characters");
    line
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Message {
    GaveUp(Problem),
    Crashed,
    SpoolEmpty,
    HeldByPrinter { until_ms: Option<u64> },
    LoadIgnored,
    PullOut,
}

/// Follows the feeder and turns what it does into a [`View`].
#[derive(Debug, Clone)]
pub struct Screen {
    state: State,
    message: Option<Message>,
    setup: Option<SetupView>,
    powered: bool,
    failed_checks: u8,
    last_activity_ms: u64,
}

impl Screen {
    /// Starts awake. `crashed` says that the feeder restarted after a hang or a crash.
    pub fn new(now_ms: u64, state: State, crashed: bool) -> Screen {
        Screen {
            state,
            message: (crashed && state != State::Empty).then_some(Message::Crashed),
            setup: None,
            powered: true,
            failed_checks: 0,
            last_activity_ms: now_ms,
        }
    }

    /// Whether the display is on. While it is off, a press must only wake it.
    pub fn awake(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_activity_ms) < SLEEP_AFTER_MS
    }

    /// Follows one update of the feeder, which is in `state` after it.
    ///
    /// `setup` is what Wi-Fi setup shows, if it is open, and `phones` how many have joined it.
    pub fn update(
        &mut self,
        now_ms: u64,
        state: State,
        update: &Update,
        setup: Option<SetupView>,
        phones: usize,
    ) {
        let was_awake = self.awake(now_ms);
        let changed = state != self.state;
        self.state = state;

        let held_ended = matches!(
            self.message,
            Some(Message::HeldByPrinter { until_ms: Some(until_ms) }) if now_ms >= until_ms
        );
        // While the message is covered, the press cannot be an answer to it.
        let covered = !self.powered || self.setup.is_some();
        let answered = update.pressed && was_awake && !covered;
        if changed || answered || held_ended {
            self.message = None;
        }

        let new_message = update
            .notes
            .iter()
            .find_map(|&note| self.message_for(now_ms, note));
        if new_message.is_some() {
            self.message = new_message;
        }
        let setup_active = setup.is_some() && phones > 0 || setup != self.setup;
        self.setup = setup;
        if changed || update.pressed || new_message.is_some() || setup_active {
            self.last_activity_ms = now_ms;
        }
    }

    /// Records whether the motor driver answered, and returns whether it has power if that changed.
    pub fn power_check(&mut self, now_ms: u64, answered: bool) -> Option<bool> {
        if answered {
            self.failed_checks = 0;
            return (!core::mem::replace(&mut self.powered, true)).then_some(true);
        }
        self.failed_checks = self.failed_checks.saturating_add(1);
        if !self.powered || self.failed_checks < MAX_FAILED_CHECKS {
            return None;
        }
        self.power_lost(now_ms);
        Some(false)
    }

    /// Records that the motor lost its power, without waiting for another check.
    pub fn power_lost(&mut self, now_ms: u64) {
        self.powered = false;
        self.last_activity_ms = now_ms;
    }

    /// What to show, with the filament at the inlet and the gear, and the buffer from 0 to 5.
    pub fn view(&self, inlet: bool, gear: bool, buffer: u8) -> View {
        if let Some(setup) = &self.setup {
            return View::Setup(setup.clone());
        }
        if !self.powered {
            return View::Message {
                title: "NO 24 V",
                lines: ["Motor has no power", "Check the 24 V plug"],
            };
        }
        if let Some(message) = self.message {
            return text(message);
        }
        let title = match self.state {
            State::Empty => "NO FILAMENT",
            State::Ready => return View::Ready,
            State::Parking | State::Loading => "LOADING",
            State::Automatic => "FEEDING",
            State::Unloading => "UNLOADING",
            State::EndHeld => {
                return View::Message {
                    title: "SPOOL EMPTY",
                    lines: ["Unload at printer", "then tap Retract"],
                };
            }
        };
        View::Status {
            title,
            inlet,
            gear,
            buffer,
        }
    }

    fn message_for(&self, now_ms: u64, note: Note) -> Option<Message> {
        match note {
            // Shown as missing power, which ends by itself.
            Note::GaveUp(Problem::Motor(MoveError::NotAnswering | MoveError::Restarted)) => None,
            Note::GaveUp(problem) => Some(Message::GaveUp(problem)),
            Note::SpoolEmpty => Some(Message::SpoolEmpty),
            Note::HeldByPrinter => Some(Message::HeldByPrinter {
                until_ms: (self.state == State::Automatic).then_some(now_ms + HELD_MS),
            }),
            Note::LoadIgnored => Some(Message::LoadIgnored),
            Note::PullOut => Some(Message::PullOut),
            Note::Entered(_) | Note::EndHeld | Note::Fed { .. } => None,
        }
    }
}

fn text(message: Message) -> View {
    let (title, lines) = match message {
        Message::GaveUp(problem) => ("STOPPED", reason(problem)),
        Message::Crashed => ("STOPPED", ["Feeder restarted", "Press Load"]),
        Message::SpoolEmpty => ("SPOOL EMPTY", ["Insert filament", ""]),
        Message::HeldByPrinter { .. } => ("HELD", ["Unload it at the", "printer first"]),
        Message::LoadIgnored => ("NOT READY", ["Let go of the", "filament"]),
        Message::PullOut => ("PULL IT OUT", ["Take it out of", "the inlet"]),
    };
    View::Message { title, lines }
}

/// What happened, and what the user can do about it.
fn reason(problem: Problem) -> [&'static str; 2] {
    match problem {
        Problem::NotGripped => ["Filament not gripped", "Push it in further"],
        Problem::ExtruderNotReached => ["Extruder not reached", "Check the tube"],
        Problem::NotFilling => ["Buffer not filling", "Check the spool"],
        Problem::NoFeed => ["No filament feed", "Check the printer"],
        Problem::NotHolding => ["Buffer not holding", "Check the filament"],
        Problem::BufferStuck => ["Buffer stuck", "Check the buffer"],
        Problem::NotEjected => ["Filament not ejected", "Pull it out"],
        Problem::Motor(MoveError::Fault) => ["Motor fault", "Let it cool down"],
        Problem::Motor(_) => ["Internal error", "Unplug and restart"],
    }
}

fn every_setup_view() -> impl Iterator<Item = SetupView> {
    [
        SetupView::JoinCode,
        SetupView::PageCode,
        SetupView::Text,
        SetupView::Connecting(
            Name::try_from("Fr\u{fc}hst\u{fc}ck im Gr\u{fc}nen 2.4 G").expect("fits"),
        ),
        SetupView::Connected(Ipv4Addr::new(255, 255, 255, 255)),
        SetupView::Failed(JoinError::WrongPassword),
        SetupView::Failed(JoinError::NotFound),
        SetupView::Failed(JoinError::NoConnection),
    ]
    .into_iter()
}

/// One view for every title and text there is. For tests and for the preview pictures.
#[doc(hidden)]
pub fn every_view() -> impl Iterator<Item = View> {
    let states = [
        (State::Empty, false, false, 0),
        (State::Ready, true, true, 0),
        (State::Loading, true, true, 0),
        (State::Automatic, true, true, 3),
        (State::Unloading, true, false, 5),
        (State::EndHeld, false, true, 0),
    ];
    let status = states
        .map(|(state, inlet, gear, buffer)| Screen::new(0, state, false).view(inlet, gear, buffer));
    let messages = [
        Message::GaveUp(Problem::NotGripped),
        Message::GaveUp(Problem::ExtruderNotReached),
        Message::GaveUp(Problem::NotFilling),
        Message::GaveUp(Problem::NoFeed),
        Message::GaveUp(Problem::NotHolding),
        Message::GaveUp(Problem::BufferStuck),
        Message::GaveUp(Problem::NotEjected),
        Message::GaveUp(Problem::Motor(MoveError::Fault)),
        Message::GaveUp(Problem::Motor(MoveError::StaleInputs)),
        Message::Crashed,
        Message::SpoolEmpty,
        Message::HeldByPrinter { until_ms: None },
        Message::LoadIgnored,
    ];
    let mut unpowered = Screen::new(0, State::Ready, false);
    unpowered.power_lost(0);
    status
        .into_iter()
        .chain(core::iter::once(unpowered.view(true, true, 0)))
        .chain(messages.map(text))
        .chain(every_setup_view().map(View::Setup))
        .chain([0, 60, 100].map(|percent| View::Updating { percent }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeder::Notes;

    const MINUTE: u64 = 60_000;

    fn update(pressed: bool, notes: &[Note]) -> Update {
        Update {
            notes: Notes::from_slice(notes).unwrap(),
            pressed,
        }
    }

    /// A screen that starts in `state` at 0 ms.
    fn screen(state: State) -> Screen {
        Screen::new(0, state, false)
    }

    /// A screen in Ready that shows why the feeder gave up, since 0 ms.
    fn stopped(problem: Problem) -> Screen {
        let mut s = screen(State::Automatic);
        let notes = [Note::GaveUp(problem), Note::Entered(State::Ready)];
        s.update(0, State::Ready, &update(false, &notes), None, 0);
        s
    }

    fn title(s: &Screen) -> &'static str {
        match s.view(true, true, 3) {
            View::Status { title, .. } | View::Message { title, .. } => title,
            View::Ready => "READY",
            View::Setup(_) => "setup",
            View::Updating { .. } => "updating",
        }
    }

    fn message(s: &Screen) -> (&'static str, [&'static str; 2]) {
        match s.view(true, true, 3) {
            View::Message { title, lines } => (title, lines),
            status => panic!("no message: {status:?}"),
        }
    }

    #[test]
    fn a_message_says_how_the_print_fares() {
        let link = Link::Online(Ipv4Addr::new(192, 168, 1, 42));
        let message = stopped(Problem::NotFilling).view(true, true, 3);
        let status = screen(State::Ready).view(true, true, 3);
        for (print, text) in [
            (Print::Pausing, "Pausing print"),
            (Print::Paused, "Print paused"),
            (Print::NotPaused, "Print NOT paused"),
        ] {
            assert_eq!(
                last_line(&message, Some(print), PrinterLink::Connected, &link),
                text
            );
            assert_eq!(
                last_line(&status, Some(print), PrinterLink::Connected, &link),
                "192.168.1.42"
            );
        }
        assert_eq!(
            last_line(&message, None, PrinterLink::Connected, &link),
            "192.168.1.42"
        );
    }

    #[test]
    fn a_printer_that_cannot_be_reached_is_told() {
        let online = Link::Online(Ipv4Addr::new(192, 168, 1, 42));
        let feeding = screen(State::Automatic).view(true, true, 3);
        let line = |print, printer, link| last_line(&feeding, print, printer, link);
        assert_eq!(
            line(None, PrinterLink::Unreachable, &online),
            "Printer offline"
        );
        for printer in [
            PrinterLink::NotSetUp,
            PrinterLink::Connecting,
            PrinterLink::Connected,
        ] {
            assert_eq!(line(None, printer, &online), "192.168.1.42");
        }
        // Without Wi-Fi, that is the cause.
        assert_eq!(
            line(None, PrinterLink::Unreachable, &Link::Lost),
            "Wi-Fi lost"
        );
        // A print that goes on without filament matters more.
        let message = stopped(Problem::NotFilling).view(true, true, 3);
        assert_eq!(
            last_line(
                &message,
                Some(Print::NotPaused),
                PrinterLink::Unreachable,
                &online
            ),
            "Print NOT paused"
        );
    }

    #[test]
    fn ready_says_what_the_buttons_do() {
        assert_eq!(screen(State::Ready).view(true, true, 0), View::Ready);
    }

    #[test]
    fn every_state_has_its_title() {
        for (state, title) in [
            (State::Empty, "NO FILAMENT"),
            (State::Parking, "LOADING"),
            (State::Loading, "LOADING"),
            (State::Automatic, "FEEDING"),
            (State::Unloading, "UNLOADING"),
        ] {
            for (inlet, gear, buffer) in [(true, false, 4), (false, true, 0)] {
                assert_eq!(
                    screen(state).view(inlet, gear, buffer),
                    View::Status {
                        title,
                        inlet,
                        gear,
                        buffer
                    }
                );
            }
        }
    }

    #[test]
    fn every_reason_has_its_text() {
        use MoveError::*;
        let internal = ["Internal error", "Unplug and restart"];
        for (problem, lines) in [
            (
                Problem::NotGripped,
                ["Filament not gripped", "Push it in further"],
            ),
            (
                Problem::ExtruderNotReached,
                ["Extruder not reached", "Check the tube"],
            ),
            (
                Problem::NotFilling,
                ["Buffer not filling", "Check the spool"],
            ),
            (
                Problem::NotHolding,
                ["Buffer not holding", "Check the filament"],
            ),
            (Problem::NoFeed, ["No filament feed", "Check the printer"]),
            (Problem::BufferStuck, ["Buffer stuck", "Check the buffer"]),
            (Problem::NotEjected, ["Filament not ejected", "Pull it out"]),
            (Problem::Motor(Fault), ["Motor fault", "Let it cool down"]),
            (Problem::Motor(WrongDriver), internal),
            (Problem::Motor(SettingsNotAccepted), internal),
            (Problem::Motor(StaleInputs), internal),
        ] {
            assert_eq!(message(&stopped(problem)), ("STOPPED", lines));
        }

        for error in [NotAnswering, Restarted] {
            let mut s = stopped(Problem::Motor(error));
            assert_eq!(title(&s), "READY");
            s.power_lost(0);
            let lines = ["Motor has no power", "Check the 24 V plug"];
            assert_eq!(message(&s), ("NO 24 V", lines));
        }

        let after = |state, note| {
            let mut s = screen(State::Automatic);
            s.update(0, state, &update(false, &[note]), None, 0);
            message(&s)
        };
        assert_eq!(
            after(State::Empty, Note::SpoolEmpty),
            ("SPOOL EMPTY", ["Insert filament", ""])
        );
        assert_eq!(
            after(State::Automatic, Note::HeldByPrinter),
            ("HELD", ["Unload it at the", "printer first"])
        );
        assert_eq!(
            after(State::Ready, Note::PullOut),
            ("PULL IT OUT", ["Take it out of", "the inlet"])
        );
        assert_eq!(
            after(State::Ready, Note::LoadIgnored),
            ("NOT READY", ["Let go of the", "filament"])
        );
        assert_eq!(
            message(&Screen::new(0, State::Ready, true)),
            ("STOPPED", ["Feeder restarted", "Press Load"])
        );
    }

    #[test]
    fn a_message_survives_its_own_change_of_state() {
        let mut s = stopped(Problem::NotFilling);
        s.update(1, State::Ready, &update(false, &[]), None, 0);
        assert_eq!(title(&s), "STOPPED");
    }

    #[test]
    fn a_press_or_a_change_of_state_removes_a_message() {
        let mut s = stopped(Problem::NotFilling);
        s.update(1, State::Ready, &update(true, &[]), None, 0);
        assert_eq!(title(&s), "READY");

        let mut s = stopped(Problem::NotFilling);
        s.update(1, State::Empty, &update(false, &[]), None, 0);
        assert_eq!(title(&s), "NO FILAMENT");
    }

    #[test]
    fn the_newer_message_wins() {
        let mut s = stopped(Problem::NotFilling);
        s.update(
            1,
            State::Ready,
            &update(true, &[Note::LoadIgnored]),
            None,
            0,
        );
        assert_eq!(title(&s), "NOT READY");
    }

    #[test]
    fn held_gives_way_to_feeding_after_half_a_minute() {
        let held = update(false, &[Note::HeldByPrinter]);
        let mut s = screen(State::Unloading);
        s.update(0, State::Automatic, &held, None, 0);
        s.update(29_999, State::Automatic, &update(false, &[]), None, 0);
        assert_eq!(title(&s), "HELD");
        s.update(30_000, State::Automatic, &update(false, &[]), None, 0);
        assert_eq!(title(&s), "FEEDING");

        let mut s = screen(State::Unloading);
        s.update(0, State::Ready, &held, None, 0);
        s.update(MINUTE, State::Ready, &update(false, &[]), None, 0);
        assert_eq!(title(&s), "HELD");
    }

    #[test]
    fn missing_power_covers_a_message_and_gives_it_back() {
        for (state, afterwards) in [(State::Ready, "STOPPED"), (State::Empty, "NO FILAMENT")] {
            let mut s = stopped(Problem::NotFilling);
            s.power_lost(1);
            assert_eq!(title(&s), "NO 24 V");
            s.update(2, State::Ready, &update(true, &[]), None, 0);
            s.update(3, state, &update(false, &[]), None, 0);
            assert_eq!(title(&s), "NO 24 V");
            s.power_check(4, true);
            assert_eq!(title(&s), afterwards);
        }
    }

    #[test]
    fn the_display_sleeps_ten_minutes_after_the_last_activity() {
        for (state, pressed) in [(State::Ready, true), (State::Empty, false)] {
            let mut s = screen(State::Ready);
            s.update(MINUTE, state, &update(pressed, &[]), None, 0);
            s.update(5 * MINUTE, state, &update(false, &[]), None, 0);
            assert!(s.awake(MINUTE + 599_999));
            assert!(!s.awake(MINUTE + 600_000));
        }
    }

    #[test]
    fn a_message_and_missing_power_wake_the_display() {
        let mut s = screen(State::Automatic);
        assert!(!s.awake(20 * MINUTE));
        let held = update(false, &[Note::HeldByPrinter]);
        s.update(20 * MINUTE, State::Automatic, &held, None, 0);
        assert!(s.awake(20 * MINUTE));

        assert!(!s.awake(40 * MINUTE));
        s.power_lost(40 * MINUTE);
        assert!(s.awake(40 * MINUTE));
    }

    #[test]
    fn the_waking_press_shows_the_message_and_the_next_removes_it() {
        let mut s = stopped(Problem::NotFilling);
        assert!(!s.awake(20 * MINUTE));
        s.update(20 * MINUTE, State::Ready, &update(true, &[]), None, 0);
        assert!(s.awake(20 * MINUTE));
        assert_eq!(title(&s), "STOPPED");
        s.update(20 * MINUTE + 500, State::Ready, &update(true, &[]), None, 0);
        assert_eq!(title(&s), "READY");
    }

    #[test]
    fn setup_covers_missing_power_and_keeps_messages() {
        let mut s = stopped(Problem::NotFilling);
        s.power_lost(0);
        let nothing = update(false, &[]);
        s.update(1, State::Ready, &nothing, Some(SetupView::JoinCode), 0);
        assert_eq!(title(&s), "setup");
        let press = update(true, &[]);
        s.update(2, State::Ready, &press, Some(SetupView::Text), 0);
        s.power_check(3, true);
        assert_eq!(title(&s), "setup");
        s.update(4, State::Ready, &nothing, None, 0);
        assert_eq!(title(&s), "STOPPED");
    }

    #[test]
    fn a_joined_phone_keeps_the_display_on() {
        for (phones, awake) in [(0, false), (1, true)] {
            let mut s = screen(State::Empty);
            let nothing = update(false, &[]);
            for minute in 0..=20 {
                let view = Some(SetupView::PageCode);
                s.update(minute * MINUTE, State::Empty, &nothing, view, phones);
            }
            assert_eq!(s.awake(20 * MINUTE), awake);
        }
    }

    #[test]
    fn a_result_of_setup_wakes_the_display() {
        let mut s = screen(State::Empty);
        let nothing = update(false, &[]);
        s.update(0, State::Empty, &nothing, Some(SetupView::JoinCode), 0);
        assert!(!s.awake(20 * MINUTE));
        let failed = SetupView::Failed(JoinError::NotFound);
        s.update(20 * MINUTE, State::Empty, &nothing, Some(failed), 0);
        assert!(s.awake(20 * MINUTE));
    }

    #[test]
    fn a_crash_is_shown_only_with_filament() {
        assert_eq!(title(&Screen::new(0, State::Ready, true)), "STOPPED");
        assert_eq!(title(&Screen::new(0, State::Empty, true)), "NO FILAMENT");
        assert_eq!(title(&Screen::new(0, State::Ready, false)), "READY");
    }

    #[test]
    fn one_failed_power_check_is_not_enough() {
        let mut s = screen(State::Ready);
        let changes = [true, false, true, false, false, false, true].map(|ok| s.power_check(0, ok));
        assert_eq!(
            changes,
            [None, None, None, None, Some(false), None, Some(true)]
        );
    }

    #[test]
    fn one_answer_ends_a_power_loss_during_use() {
        let mut s = screen(State::Ready);
        s.power_lost(0);
        assert_eq!(s.power_check(1, false), None);
        assert_eq!(s.power_check(2, true), Some(true));
        assert_eq!(title(&s), "READY");
    }

    #[test]
    fn the_held_end_shows_what_to_do() {
        let screen = Screen::new(0, State::EndHeld, false);
        assert_eq!(
            screen.view(false, true, 0),
            View::Message {
                title: "SPOOL EMPTY",
                lines: ["Unload at printer", "then tap Retract"],
            }
        );
    }
}
