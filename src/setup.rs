//! When Wi-Fi setup is open and what it shows.

use core::net::Ipv4Addr;

use crate::feeder::State;

/// How long Load must be held to open setup.
const HOLD_MS: u64 = 3_000;

/// How long setup stays open after a network has worked.
const JOINED_MS: u64 = 30_000;

/// The name of a network, up to the 32 bytes that Wi-Fi allows.
pub type Name = heapless::String<32>;

/// Why a network could not be joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinError {
    /// The network refused the password.
    WrongPassword,
    /// No network with that name is in reach.
    NotFound,
    /// Anything else, such as a missing address.
    NoConnection,
}

/// What setup shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupView {
    /// The code for joining the feeder's own Wi-Fi.
    JoinCode,
    /// The code for the page, once a phone has joined.
    PageCode,
    /// Everything the codes contain, to be typed.
    Text,
    /// The network that is being tried.
    Connecting(Name),
    /// It worked, and the feeder has this address.
    Connected(Ipv4Addr),
    /// It did not work.
    Failed(JoinError),
}

/// The inputs that setup follows.
#[derive(Debug, Clone, Copy)]
pub struct Inputs {
    /// State of the feeder.
    pub state: State,
    /// Whether Inlet 1 sees filament.
    pub filament: bool,
    /// Whether Load is down.
    pub load: bool,
    /// Whether Retract is down.
    pub retract: bool,
    /// Whether the display was on before this update.
    pub awake: bool,
    /// Phones that have joined the feeder's own Wi-Fi.
    pub phones: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    Waiting,
    Trying(Name),
    Joined { address: Ipv4Addr, since_ms: u64 },
    Failed(JoinError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    Up,
    Down {
        since_ms: u64,
    },
    /// Down, but this press has woken the display or has already done something.
    Spent,
}

impl Button {
    /// Follows the button and returns true when a press short enough for a tap ends.
    fn update(&mut self, now_ms: u64, down: bool, awake: bool) -> bool {
        let before = *self;
        *self = match (before, down) {
            (_, false) => Button::Up,
            (Button::Up, true) if awake => Button::Down { since_ms: now_ms },
            (Button::Up, true) => Button::Spent,
            (before, true) => before,
        };
        !down && matches!(before, Button::Down { since_ms } if now_ms - since_ms < HOLD_MS)
    }

    fn held(&self, now_ms: u64) -> bool {
        matches!(self, Button::Down { since_ms } if now_ms - since_ms >= HOLD_MS)
    }
}

/// Decides when setup is open. It never is while the feeder has filament.
#[derive(Debug, Clone)]
pub struct Setup {
    /// False without a working radio.
    available: bool,
    open: bool,
    as_text: bool,
    stage: Stage,
    phones: usize,
    load: Button,
    retract: Button,
}

impl Setup {
    /// Starts open or closed.
    pub const fn new(open: bool) -> Setup {
        Setup {
            available: true,
            open,
            as_text: false,
            stage: Stage::Waiting,
            phones: 0,
            load: Button::Up,
            retract: Button::Up,
        }
    }

    /// Closes setup for good, because there is no radio.
    pub fn disable(&mut self) {
        self.available = false;
        self.close();
    }

    /// Follows the inputs. To be called every millisecond.
    pub fn update(&mut self, now_ms: u64, inputs: &Inputs) {
        self.phones = inputs.phones;
        let load_tapped = self.load.update(now_ms, inputs.load, inputs.awake);
        let retract_tapped = self.retract.update(now_ms, inputs.retract, inputs.awake);

        if inputs.state != State::Empty || inputs.filament {
            self.close();
        } else if !self.open {
            if self.available && self.load.held(now_ms) {
                self.open = true;
                self.load = Button::Spent;
            }
        } else if retract_tapped || self.joined_long_ago(now_ms) {
            self.close();
        } else if load_tapped {
            match self.stage {
                Stage::Waiting => self.as_text = !self.as_text,
                Stage::Failed(_) => self.stage = Stage::Waiting,
                Stage::Trying(_) | Stage::Joined { .. } => {}
            }
        }
    }

    /// Records that the network `name` is being tried.
    pub fn trying(&mut self, name: Name) {
        if self.open {
            self.as_text = false;
            self.stage = Stage::Trying(name);
        }
    }

    /// Records how the try ended.
    pub fn finished(&mut self, now_ms: u64, result: Result<Ipv4Addr, JoinError>) {
        if matches!(self.stage, Stage::Trying(_)) {
            self.stage = match result {
                Ok(address) => Stage::Joined {
                    address,
                    since_ms: now_ms,
                },
                Err(error) => Stage::Failed(error),
            };
        }
    }

    /// Whether setup is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether the feeder's own Wi-Fi is on. It goes off together with the display.
    pub fn hotspot_on(&self, awake: bool) -> bool {
        self.open && awake
    }

    /// What to show, or `None` while setup is closed.
    pub fn view(&self) -> Option<SetupView> {
        self.open.then(|| match &self.stage {
            Stage::Waiting if self.as_text => SetupView::Text,
            Stage::Waiting if self.phones > 0 => SetupView::PageCode,
            Stage::Waiting => SetupView::JoinCode,
            Stage::Trying(name) => SetupView::Connecting(name.clone()),
            Stage::Joined { address, .. } => SetupView::Connected(*address),
            Stage::Failed(error) => SetupView::Failed(*error),
        })
    }

    fn joined_long_ago(&self, now_ms: u64) -> bool {
        matches!(self.stage, Stage::Joined { since_ms, .. } if now_ms - since_ms >= JOINED_MS)
    }

    fn close(&mut self) {
        self.open = false;
        self.as_text = false;
        self.stage = Stage::Waiting;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 42);

    struct Bench {
        setup: Setup,
        now_ms: u64,
        inputs: Inputs,
    }

    impl Bench {
        fn new(open: bool) -> Bench {
            Bench {
                setup: Setup::new(open),
                now_ms: 0,
                inputs: Inputs {
                    state: State::Empty,
                    filament: false,
                    load: false,
                    retract: false,
                    awake: true,
                    phones: 0,
                },
            }
        }

        fn run(&mut self, ms: u64) {
            for _ in 0..ms {
                self.setup.update(self.now_ms, &self.inputs);
                self.now_ms += 1;
            }
        }

        fn tap_load(&mut self) {
            self.inputs.load = true;
            self.run(200);
            self.inputs.load = false;
            self.run(200);
        }

        fn view(&self) -> Option<SetupView> {
            self.setup.view()
        }

        fn try_network(&mut self, result: Result<Ipv4Addr, JoinError>) {
            self.setup.trying(Name::try_from("Home").unwrap());
            self.setup.finished(self.now_ms, result);
        }
    }

    #[test]
    fn load_held_for_three_seconds_opens_setup() {
        let mut b = Bench::new(false);
        b.inputs.load = true;
        b.run(3_000); // the last update is at 2,999 ms
        assert_eq!(b.view(), None);
        b.run(1);
        assert_eq!(b.view(), Some(SetupView::JoinCode));

        for state in [State::Ready, State::Automatic, State::Loading] {
            let mut b = Bench::new(false);
            b.inputs.state = state;
            b.inputs.load = true;
            b.run(10_000);
            assert!(!b.setup.is_open());
        }
    }

    #[test]
    fn a_waking_press_never_opens_setup() {
        let mut b = Bench::new(false);
        b.inputs.awake = false;
        b.inputs.load = true;
        b.run(1);
        b.inputs.awake = true;
        b.run(10_000);
        assert!(!b.setup.is_open());
    }

    #[test]
    fn the_press_that_opened_setup_does_not_switch_to_text() {
        let mut b = Bench::new(false);
        b.inputs.load = true;
        b.run(4_000);
        b.inputs.load = false;
        b.run(100);
        assert_eq!(b.view(), Some(SetupView::JoinCode));
    }

    #[test]
    fn a_tap_switches_between_code_and_text() {
        for (phones, code) in [(0, SetupView::JoinCode), (1, SetupView::PageCode)] {
            let mut b = Bench::new(true);
            b.inputs.phones = phones;
            b.tap_load();
            assert_eq!(b.view(), Some(SetupView::Text));
            b.tap_load();
            assert_eq!(b.view(), Some(code));
        }
    }

    #[test]
    fn filament_retract_and_success_close_setup() {
        let mut b = Bench::new(true);
        b.inputs.filament = true;
        b.run(1);
        assert!(!b.setup.is_open());

        let mut b = Bench::new(true);
        b.inputs.retract = true;
        b.run(200);
        b.inputs.retract = false;
        b.run(1);
        assert!(!b.setup.is_open());

        let mut b = Bench::new(true);
        b.try_network(Ok(ADDRESS));
        b.run(30_000);
        assert_eq!(b.view(), Some(SetupView::Connected(ADDRESS)));
        b.run(1);
        assert!(!b.setup.is_open());

        let mut b = Bench::new(true);
        b.try_network(Ok(ADDRESS));
        b.inputs.filament = true;
        b.run(1);
        assert!(!b.setup.is_open());
    }

    #[test]
    fn a_phone_changes_the_code_and_leaving_changes_it_back() {
        let mut b = Bench::new(true);
        for (phones, view) in [
            (0, SetupView::JoinCode),
            (2, SetupView::PageCode),
            (0, SetupView::JoinCode),
        ] {
            b.inputs.phones = phones;
            b.run(1);
            assert_eq!(b.view(), Some(view));
        }
    }

    #[test]
    fn failures_are_shown_until_the_next_try() {
        for error in [
            JoinError::WrongPassword,
            JoinError::NotFound,
            JoinError::NoConnection,
        ] {
            let mut b = Bench::new(true);
            b.try_network(Err(error));
            b.run(60_000);
            assert_eq!(b.view(), Some(SetupView::Failed(error)));
            b.tap_load();
            assert_eq!(b.view(), Some(SetupView::JoinCode));
            b.try_network(Err(error));
            b.try_network(Ok(ADDRESS));
            assert_eq!(b.view(), Some(SetupView::Connected(ADDRESS)));
        }
    }

    #[test]
    fn a_try_names_the_network() {
        let mut b = Bench::new(true);
        b.tap_load();
        b.setup.trying(Name::try_from("Home").unwrap());
        let connecting = SetupView::Connecting(Name::try_from("Home").unwrap());
        assert_eq!(b.view(), Some(connecting));
    }

    #[test]
    fn a_result_after_closing_changes_nothing() {
        let mut b = Bench::new(true);
        b.setup.trying(Name::try_from("Home").unwrap());
        b.inputs.filament = true;
        b.run(1);
        b.setup.finished(b.now_ms, Ok(ADDRESS));
        assert_eq!(b.view(), None);
    }

    #[test]
    fn without_a_radio_setup_never_opens() {
        let mut b = Bench::new(true);
        b.setup.disable();
        assert!(!b.setup.is_open());
        b.inputs.load = true;
        b.run(10_000);
        assert!(!b.setup.is_open());
    }

    #[test]
    fn the_hotspot_follows_the_display() {
        assert!(Setup::new(true).hotspot_on(true));
        assert!(!Setup::new(true).hotspot_on(false));
        assert!(!Setup::new(false).hotspot_on(true));
    }
}
