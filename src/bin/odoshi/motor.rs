//! Turns the motor as the feeder says.

use core::cell::{Cell, RefCell};
use core::convert::Infallible;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::mutex::{Mutex as AsyncMutex, MutexGuard};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Ticker, Timer};
use esp_hal::Async;
use esp_hal::gpio::{Level as PinLevel, Output};
use esp_hal::peripherals::{RMT, RMT_CH0, RMT_CH1};
use esp_hal::rmt::{PulseCode, Rmt, RmtConfig, TxChannel, TxConfig};
use esp_hal::time::Rate;
use odoshi::feeder::{Action, Feeder, State, Update};
use odoshi::input::{Input, Level};
use odoshi::moonraker::PrintState;
use odoshi::motion::{BURST_STEPS, InputSample, MoveError, STEP_PERIOD_US, inputs_fresh};
use odoshi::pause::PauseGuard;
use odoshi::report::{Event, EventKind, WifiEvent};
use odoshi::screen::{Screen, View};
use odoshi::setup;
use odoshi::tmc2209::Register;
use odoshi::web::Status;

use crate::buzzer::BEEP;
use crate::driver::Driver;
use crate::{display, output, printer, storage, wifi};

/// The latest input sample. `sampled_us` is 0 until the first real one.
pub static INPUTS: Mutex<CriticalSectionRawMutex, Cell<InputSample>> =
    Mutex::new(Cell::new(InputSample {
        sampled_us: 0,
        changed_us: 0,
        settled: [Level::Low; Input::COUNT],
    }));

/// What the feeder is doing, for the status page.
pub static STATUS: Mutex<CriticalSectionRawMutex, RefCell<Status>> =
    Mutex::new(RefCell::new(Status {
        state: State::Empty,
        view: View::Message {
            title: "odoshi",
            lines: ["Starting", ""],
        },
        inlet: false,
        gear: false,
        buffer: 0,
        print: None,
    }));

/// Whether the motor is powered.
pub static MOTOR_ON: AtomicBool = AtomicBool::new(false);

/// Held while the motor is in use, and by a firmware update, during which the feeder does nothing.
pub static IN_USE: AsyncMutex<CriticalSectionRawMutex, ()> = AsyncMutex::new(());

/// Set after something else has used the display, so that it shows the feeder again.
pub static REDRAW: AtomicBool = AtomicBool::new(false);

/// Set by the web server to run the bench test of the no-feed alarm.
#[cfg(feature = "no-feed-test")]
pub static NO_FEED_TEST: AtomicBool = AtomicBool::new(false);

/// Whether the feeder is in [`State::Automatic`], where changes of the buffer are not reported.
pub static QUIET: AtomicBool = AtomicBool::new(false);

/// When the powered motor last made progress, in milliseconds since start, wrapping around.
pub static PROGRESS_MS: AtomicU32 = AtomicU32::new(0);

/// Until when flash writes have held up everything, in microseconds since start.
static STALLED_UNTIL_US: Mutex<CriticalSectionRawMutex, Cell<u64>> = Mutex::new(Cell::new(0));

/// Time between two looks at the inputs.
const CHECK_PERIOD: Duration = Duration::from_millis(1);

/// Time without steps before the direction changes.
const REVERSAL_PAUSE: Duration = Duration::from_millis(1);

/// Time the driver needs at standstill to tune itself.
const TUNING_WAIT: Duration = Duration::from_millis(150);

const PROGRESS_PERIOD: Duration = Duration::from_millis(100);

/// Time between two status reads. Below 100 ms, so that a retried read, which adds 20 ms, does not
/// stretch it much past that.
const HEALTH_PERIOD: Duration = Duration::from_millis(90);

/// Time between two checks for 24 V while the motor is off.
const POWER_CHECK_PERIOD: Duration = Duration::from_secs(2);

const STEP_HIGH_US: u16 = 10;

const STEP: PulseCode = PulseCode::new(
    PinLevel::High,
    STEP_HIGH_US,
    PinLevel::Low,
    STEP_PERIOD_US - STEP_HIGH_US,
);

/// Reports whether the driver answers, then does what the feeder says.
///
/// `crashed` says that this start follows a hang or a crash.
#[embassy_executor::task]
pub async fn motor_task(
    enable: Output<'static>,
    direction_pin: Output<'static>,
    step_pin: Output<'static>,
    rmt: RMT<'static>,
    // Two channels, because a burst needs the memory of both.
    rmt_channels: (RMT_CH0<'static>, RMT_CH1<'static>),
    driver: Driver,
    crashed: bool,
) {
    let rmt = Rmt::new(rmt, RmtConfig::default())
        .expect("the default RMT clock is valid")
        .into_async();
    let config = TxConfig::default()
        .with_tick_rate(Rate::from_mhz(1))
        .with_idle_level(PinLevel::Low);
    let step_channel = rmt
        .async_tx_channel(rmt_channels, config)
        .expect("a tick of 1 µs is valid")
        .with_pin(step_pin);
    let mut motor = Motor {
        enable,
        direction_pin,
        step_channel,
        driver,
    };

    let answers = motor.driver.read(Register::Ioin).await.is_ok();
    emit_now(EventKind::DriverCheck { answers });
    output::REPLAY.signal(!answers);

    while latest_inputs().sampled_us == 0 {
        Timer::after(CHECK_PERIOD).await;
    }
    let watcher = FeederWatcher::new(latest_inputs(), crashed);
    if !answers {
        watcher.screen.borrow_mut().power_lost(now_ms());
    }
    loop {
        // Dropping an unfinished check lets the motor start at once.
        let Either::First(_in_use) =
            select(watcher.until_on(), check_power(&watcher, &mut motor.driver)).await;
        motor.run(&watcher).await;
    }
}

/// Checks for 24 V again and again, for as long as the motor is off.
async fn check_power(watcher: &FeederWatcher, driver: &mut Driver) -> Infallible {
    loop {
        Timer::after(POWER_CHECK_PERIOD).await;
        let answers = driver.read(Register::Ioin).await.is_ok();
        watcher.power_checked(answers);
    }
}

/// An update that is still to be reported.
struct Pending {
    now_ms: u64,
    /// Whether the display was on before it.
    awake: bool,
    update: Update,
}

/// What is left to report after an update with the action at [`Action::Off`].
struct Stop {
    pending: Pending,
    /// When the button press was accepted, if one turned the action to `Off` in this update.
    pressed_us: Option<u64>,
}

/// Keeps the feeder up to date and reports what it does.
///
/// One of the `until_…` methods runs at any time, so the feeder never misses an input.
struct FeederWatcher {
    feeder: RefCell<Feeder>,
    screen: RefCell<Screen>,
    /// What the display was last told to show.
    shown: RefCell<Option<display::Shown>>,
    /// The sample of the last update.
    seen: Cell<InputSample>,
    /// Says when a running print is to be paused.
    pause: RefCell<PauseGuard>,
    #[cfg(feature = "no-feed-test")]
    bench: RefCell<odoshi::bench::NoFeedTest>,
}

impl FeederWatcher {
    fn new(sample: InputSample, crashed: bool) -> FeederWatcher {
        let feeder = Feeder::new(&sample);
        let screen = Screen::new(now_ms(), feeder.state(), crashed);
        FeederWatcher {
            feeder: RefCell::new(feeder),
            screen: RefCell::new(screen),
            shown: RefCell::new(None),
            seen: Cell::new(sample),
            #[cfg(feature = "no-feed-test")]
            bench: Default::default(),
            pause: RefCell::new(PauseGuard::new(
                crashed && sample.settled[Input::Inlet1 as usize] == Level::High,
            )),
        }
    }

    fn action(&self) -> Action {
        self.feeder.borrow().action()
    }

    /// Call it before the burst, so that one cut short counts too much and never too little.
    fn count_burst(&self) {
        self.feeder.borrow_mut().moved(BURST_STEPS);
    }

    async fn until_on(&self) -> MutexGuard<'static, CriticalSectionRawMutex, ()> {
        loop {
            {
                let in_use = IN_USE.lock().await;
                let Some(stop) = self.update() else {
                    return in_use;
                };
                self.report(&stop.pending);
            }
            Timer::after(CHECK_PERIOD).await;
        }
    }

    async fn until_off(&self) -> Stop {
        loop {
            if let Some(stop) = self.update() {
                return stop;
            }
            Timer::after(CHECK_PERIOD).await;
        }
    }

    async fn until_end(&self) -> Result<Stop, MoveError> {
        loop {
            if let Some(stop) = self.update_powered()? {
                return Ok(stop);
            }
            Timer::after(CHECK_PERIOD).await;
        }
    }

    /// [`FeederWatcher::update`] for a motor that is on or about to be, which needs fresh inputs.
    fn update_powered(&self) -> Result<Option<Stop>, MoveError> {
        check_freshness()?;
        Ok(self.update())
    }

    /// Updates the feeder. If the motor is to be off, returns what is left to report, so that the
    /// caller can switch it off first. Otherwise reports it here.
    fn update(&self) -> Option<Stop> {
        let sample = latest_inputs();
        let before = self.seen.replace(sample);
        let was_off = self.action() == Action::Off;
        let now_ms = now_ms();
        let awake = self.screen.borrow().awake(now_ms);
        self.hear_printer(now_ms);
        let keep_end = self.pause.borrow().keep_end(printer::spool_end());
        self.feeder.borrow_mut().set_keep_end(keep_end);
        let report = printer::PRINTER.lock(Cell::get);
        let printing = report.map(|report| report.state == PrintState::Printing);
        self.feeder.borrow_mut().set_printing(printing);
        // The bench test fakes only what the feeder hears; the pause rules hear the real printer.
        #[cfg(feature = "no-feed-test")]
        let report = self.bench.borrow_mut().report(
            NO_FEED_TEST.swap(false, Ordering::Relaxed),
            report,
            self.feeder.borrow().state() == State::Automatic,
        );
        self.feeder.borrow_mut().set_printer_report(report);
        self.feeder.borrow_mut().set_cold_release(
            printer::WARM.lock(Cell::get),
            printer::cold_release_minutes(),
        );
        self.feeder
            .borrow_mut()
            .set_heated_only(printer::heated_only());
        let update = self.feeder.borrow_mut().update(now_ms, &sample, awake);
        self.watch_print(&sample, &update);
        let pending = Pending {
            now_ms,
            awake,
            update,
        };
        if self.action() != Action::Off {
            self.report(&pending);
            return None;
        }
        let pressed = [Input::Load, Input::Retract].into_iter().any(|button| {
            let level = |sample: &InputSample| sample.settled[button as usize];
            (level(&before), level(&sample)) == (Level::High, Level::Low)
        });
        Some(Stop {
            pending,
            pressed_us: (pressed && !was_off).then_some(sample.changed_us),
        })
    }

    /// Passes on to the pause rules what the printer has said.
    fn hear_printer(&self, now_ms: u64) {
        let mut pause = self.pause.borrow_mut();
        if printer::PRINTER_CHANGED.swap(false, Ordering::Relaxed) {
            pause.forget();
            self.feeder.borrow_mut().forget_printer();
        }
        if let Some(ok) = printer::ANSWER.try_take() {
            pause.answered(ok, now_ms);
        }
        pause.printer(printer::PRINTER.lock(Cell::get));
        pause.tick(now_ms);
    }

    /// Passes on to the pause rules what the feeder has done, and asks for a pause if one is due.
    fn watch_print(&self, sample: &InputSample, update: &Update) {
        let mut pause = self.pause.borrow_mut();
        let inlet = sample.settled[Input::Inlet1 as usize] == Level::High;
        pause.feeder(inlet, update.pressed, &update.notes, printer::spool_end());
        if pause.due() {
            printer::PAUSE.signal(());
        }
    }

    /// Ends what the feeder was doing because of `error`. The motor must already be off.
    fn fail(&self, error: MoveError) {
        let now_ms = now_ms();
        let awake = self.screen.borrow().awake(now_ms);
        let update = self
            .feeder
            .borrow_mut()
            .failed(now_ms, &latest_inputs(), error);
        self.watch_print(&latest_inputs(), &update);
        if matches!(error, MoveError::NotAnswering | MoveError::Restarted) {
            self.screen.borrow_mut().power_lost(now_ms);
        }
        self.report(&Pending {
            now_ms,
            awake,
            update,
        });
    }

    /// Records whether the driver answered, which it does only with 24 V.
    fn power_checked(&self, answered: bool) {
        let change = self.screen.borrow_mut().power_check(now_ms(), answered);
        if let Some(answers) = change {
            emit_now(EventKind::DriverCheck { answers });
        }
    }

    /// Reports an update and passes it on to the display. If the motor is to be off, it must
    /// already be off.
    fn report(&self, pending: &Pending) {
        let Pending {
            now_ms,
            awake,
            update,
        } = pending;
        for &note in &update.notes {
            emit_now(EventKind::Feeder(note));
            if note.beeps() {
                BEEP.signal(());
            }
        }
        let feeder = self.feeder.borrow();
        QUIET.store(feeder.state() == State::Automatic, Ordering::Relaxed);

        let filament = |input: Input| self.seen.get().settled[input as usize] == Level::High;
        let pressed = |button: Input| !filament(button);
        let inputs = setup::Inputs {
            state: feeder.state(),
            filament: filament(Input::Inlet1),
            load: pressed(Input::Load),
            retract: pressed(Input::Retract),
            awake: *awake,
            phones: wifi::PHONES.load(Ordering::Relaxed),
        };
        let (was_open, is_open, setup_view) = wifi::SETUP.lock(|setup| {
            let mut setup = setup.borrow_mut();
            let was_open = setup.is_open();
            setup.update(*now_ms, &inputs);
            (was_open, setup.is_open(), setup.view())
        });
        if is_open != was_open {
            wifi::emit(match is_open {
                true => WifiEvent::SetupOpen,
                false => WifiEvent::SetupClosed,
            });
        }

        let mut screen = self.screen.borrow_mut();
        screen.update(*now_ms, feeder.state(), update, setup_view, inputs.phones);
        let awake = screen.awake(*now_ms);
        // The feeder's own Wi-Fi goes off together with the display.
        wifi::HOTSPOT_WANTED.store(is_open && awake, Ordering::Relaxed);

        let (inlet, gear, buffer) = (inputs.filament, filament(Input::Inlet2), feeder.buffer());
        let print = self.pause.borrow().print();
        let status = Status {
            state: feeder.state(),
            view: screen.view(inlet, gear, buffer),
            inlet,
            gear,
            buffer,
            print,
        };
        let show = awake.then(|| {
            let printer = printer::PRINTER_LINK.lock(Cell::get);
            (
                status.view.clone(),
                print,
                printer,
                wifi::LINK.lock(Cell::get),
            )
        });
        STATUS.lock(|shared| {
            if *shared.borrow() != status {
                shared.replace(status);
            }
        });
        let mut shown = self.shown.borrow_mut();
        if REDRAW.swap(false, Ordering::Relaxed) || *shown != show {
            shown.clone_from(&show);
            display::SHOW.signal(show);
        }
    }
}

/// The motor, its driver and the pins between them.
struct Motor<'a> {
    enable: Output<'static>,
    direction_pin: Output<'static>,
    step_channel: TxChannel<'a, Async>,
    driver: Driver,
}

impl Motor<'_> {
    /// Prepares the driver and runs the motor until the action is [`Action::Off`] or an error ends
    /// it.
    async fn run(&mut self, watcher: &FeederWatcher) {
        let preparing = async {
            while !storage::all_stored() {
                Timer::after(CHECK_PERIOD).await;
            }
            self.driver.configure().await?;
            // The checks pause while the motor runs, so this is what ends a report of missing 24 V.
            watcher.power_checked(true);
            Ok(())
        };
        match select(watcher.until_off(), preparing).await {
            Either::First(stop) => watcher.report(&stop.pending),
            Either::Second(Err(error)) => watcher.fail(error),
            Either::Second(Ok(())) => self.run_powered(watcher).await,
        }
    }

    /// Powers the motor and does what the feeder says until the motor must be off. If it must be
    /// off already, it is never switched on.
    async fn run_powered(&mut self, watcher: &FeederWatcher) {
        // The inputs can have changed since `until_off` last looked. Nothing from here to
        // switching on waits, so this is the last chance to see it.
        match watcher.update_powered() {
            Ok(None) => {}
            Ok(Some(stop)) => return watcher.report(&stop.pending),
            Err(error) => return watcher.fail(error),
        }

        let driver_ready = Signal::<NoopRawMutex, ()>::new();
        let (ended, off_us) = {
            // Pinned here and not inside the `select3`, which would drop them, and so clean up
            // the UART and the pulses and give the log back, before the motor is off.
            let supervising = pin!(supervise_driver(&mut self.driver, watcher, &driver_ready));
            let stepping = pin!(async {
                driver_ready.wait().await;
                send_bursts(watcher, &mut self.direction_pin, &mut self.step_channel).await
            });
            // Declared last, so that it is also dropped first.
            let mut power = MotorPower::on(&mut self.enable);

            let running = select3(watcher.until_end(), supervising, stepping);
            #[cfg(feature = "hang-test")]
            let running = crate::hang::during(running);
            let ended = running.await;
            (ended, power.off())
        };

        match ended {
            Either3::First(Ok(stop)) => {
                watcher.report(&stop.pending);
                if let Some(pressed_us) = stop.pressed_us {
                    emit_now(EventKind::MotorOff {
                        after_us: off_us.saturating_sub(pressed_us) as u32,
                    });
                }
            }
            Either3::First(Err(error))
            | Either3::Second(Err(error))
            | Either3::Third(Err(error)) => watcher.fail(error),
        }
    }
}

/// Keeps the motor powered until [`MotorPower::off`] is called or this is dropped.
struct MotorPower<'a> {
    enable: &'a mut Output<'static>,
}

impl<'a> MotorPower<'a> {
    fn on(enable: &'a mut Output<'static>) -> MotorPower<'a> {
        // Before `MOTOR_ON`, so that the watchdog never judges the progress of an earlier run.
        report_progress();
        MOTOR_ON.store(true, Ordering::Relaxed);
        enable.set_low();
        MotorPower { enable }
    }

    /// Switches the motor off and returns when that happened, in microseconds since start.
    fn off(&mut self) -> u64 {
        self.enable.set_high();
        let off_us = Instant::now().as_micros();
        MOTOR_ON.store(false, Ordering::Relaxed);
        off_us
    }
}

impl Drop for MotorPower<'_> {
    fn drop(&mut self) {
        self.off();
    }
}

fn now_ms() -> u64 {
    Instant::now().as_millis()
}

fn latest_inputs() -> InputSample {
    INPUTS.lock(Cell::get)
}

fn check_freshness() -> Result<(), MoveError> {
    let stalled_until_us = STALLED_UNTIL_US.lock(Cell::get);
    if inputs_fresh(
        Instant::now().as_micros(),
        &latest_inputs(),
        stalled_until_us,
    ) {
        Ok(())
    } else {
        Err(MoveError::StaleInputs)
    }
}

/// Lets the powered driver tune itself, signals `ready` and then keeps checking its health.
async fn supervise_driver(
    driver: &mut Driver,
    watcher: &FeederWatcher,
    ready: &Signal<NoopRawMutex, ()>,
) -> Result<Infallible, MoveError> {
    Timer::after(PROGRESS_PERIOD).await;
    report_progress();
    Timer::after(TUNING_WAIT - PROGRESS_PERIOD).await;

    // Started before `verify`, which is the first of the health checks.
    let mut health_checks = Ticker::every(HEALTH_PERIOD);
    driver.verify().await?;
    ready.signal(());
    loop {
        health_checks.next().await;
        driver.healthy().await?;
        // While the motor should turn, only bursts count, or else this would hide that they stopped.
        if watcher.action() == Action::Hold && check_freshness().is_ok() {
            report_progress();
        }
    }
}

/// Sends bursts while the feeder wants movement, until the inputs are stale. Holds the log
/// meanwhile, because flash access would stop everything else.
async fn send_bursts(
    watcher: &FeederWatcher,
    direction_pin: &mut Output<'static>,
    step_channel: &mut TxChannel<'_, Async>,
) -> Result<Infallible, MoveError> {
    let pulses = [STEP; BURST_STEPS as usize];
    let mut log = None;
    let mut last_step = Instant::now();
    // The action can change during every wait, so each one is followed by a new look at it.
    loop {
        let direction = match watcher.action() {
            Action::Feed => PinLevel::High,
            Action::PullBack => PinLevel::Low,
            Action::Hold | Action::Off => {
                log = None;
                Timer::after(CHECK_PERIOD).await;
                continue;
            }
        };
        if log.is_none() {
            log = Some(storage::LOG.lock().await);
            continue;
        }
        if direction_pin.output_level() != direction {
            if last_step.elapsed() < REVERSAL_PAUSE {
                Timer::at(last_step + REVERSAL_PAUSE).await;
                continue;
            }
            direction_pin.set_level(direction);
        }

        check_freshness()?;
        report_progress();
        watcher.count_burst();
        step_channel
            .transmit_async(&pulses)
            .await
            .expect("a burst fits into the channel memory");
        last_step = Instant::now();
    }
}

/// Runs `write`, which stops everything while it writes to flash, so that the motor, which must
/// not be moving, does not count that as a fault.
pub fn flash_stall<T>(write: impl FnOnce() -> T) -> T {
    // Set beforehand, because the feeder can run before this thread does after the write.
    STALLED_UNTIL_US.lock(|until| until.set(u64::MAX));
    let result = write();
    report_progress();
    STALLED_UNTIL_US.lock(|until| until.set(Instant::now().as_micros()));
    result
}

fn report_progress() {
    PROGRESS_MS.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
}

fn emit_now(kind: EventKind) {
    output::emit(Event {
        at_ms: Instant::now().as_millis(),
        kind,
    });
}
