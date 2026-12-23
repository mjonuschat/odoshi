//! Turns the motor while a button is held.

use core::cell::Cell;
use core::convert::Infallible;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Ticker, Timer};
use esp_hal::Async;
use esp_hal::gpio::{Level as PinLevel, Output};
use esp_hal::peripherals::{RMT, RMT_CH0, RMT_CH1};
use esp_hal::rmt::{PulseCode, Rmt, RmtConfig, TxChannel, TxConfig};
use esp_hal::time::Rate;
use odoshi::input::{Input, Level};
use odoshi::motion::{
    BURST_STEPS, Direction, End, InputSample, MoveError, Phase, Request, STEP_PERIOD_US,
    StopReason, Travel, Trigger, check,
};
use odoshi::report::{Event, EventKind};
use odoshi::tmc2209::Register;

use crate::driver::Driver;
use crate::{output, storage};

/// The latest input sample. It starts as both buttons held, so that no press counts before the
/// first real sample.
pub static INPUTS: Mutex<CriticalSectionRawMutex, Cell<InputSample>> =
    Mutex::new(Cell::new(InputSample {
        sampled_us: 0,
        changed_us: 0,
        raw: [Level::Low; Input::COUNT],
        settled: [Level::Low; Input::COUNT],
    }));

/// Whether the motor is powered.
pub static MOTOR_ON: AtomicBool = AtomicBool::new(false);

/// When a powered move last made progress, in milliseconds since start, wrapping around.
pub static PROGRESS_MS: AtomicU32 = AtomicU32::new(0);

/// How long the motor is on before a hang build hangs.
#[cfg(any(
    feature = "hang-all",
    feature = "hang-motor",
    feature = "hang-sampling"
))]
pub const HANG_AFTER: Duration = Duration::from_millis(500);

/// Time between two looks at the inputs.
const CHECK_PERIOD: Duration = Duration::from_millis(1);

/// Time the driver needs at standstill to tune itself.
const TUNING_WAIT: Duration = Duration::from_millis(150);

const PROGRESS_PERIOD: Duration = Duration::from_millis(100);

/// Time between two status reads. Below 100 ms, so that a retried read, which adds 20 ms, does not
/// stretch it much past that.
const HEALTH_PERIOD: Duration = Duration::from_millis(90);

const STEP_HIGH_US: u16 = 10;

const STEP: PulseCode = PulseCode::new(
    PinLevel::High,
    STEP_HIGH_US,
    PinLevel::Low,
    STEP_PERIOD_US - STEP_HIGH_US,
);

/// Reports whether the driver answers, then runs one move per button press.
#[embassy_executor::task]
pub async fn motor_task(
    enable: Output<'static>,
    direction_pin: Output<'static>,
    step_pin: Output<'static>,
    rmt: RMT<'static>,
    // Two channels, because a burst needs the memory of both.
    rmt_channels: (RMT_CH0<'static>, RMT_CH1<'static>),
    driver: Driver,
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

    let mut trigger = Trigger::new();
    loop {
        match trigger.poll(&INPUTS.lock(Cell::get)) {
            Some(Request::Start(direction)) => motor.run_move(direction).await,
            Some(Request::Blocked) => emit_now(EventKind::MoveStopped {
                steps: 0,
                reason: StopReason::BufferMoved,
                off_after_us: None,
            }),
            None => {}
        }
        Timer::after(CHECK_PERIOD).await;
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
    async fn run_move(&mut self, direction: Direction) {
        emit_now(EventKind::MoveStarted(direction));

        let preparing = async {
            while !storage::all_stored() {
                Timer::after(CHECK_PERIOD).await;
            }
            // Flash access stops everything else, so nobody else may have it while the motor is on.
            let log = storage::LOG.lock().await;
            self.driver.configure().await.map(|()| log)
        };
        let prepared = select(stop_watch(direction, Phase::Preparing), preparing).await;

        let kind = match prepared {
            Either::First(end) => result(end, 0, None),
            Either::Second(Err(error)) => result(End::Failed(error), 0, None),
            Either::Second(Ok(log)) => {
                let kind = self.run_powered(direction).await;
                drop(log);
                kind
            }
        };
        emit_now(kind);
    }

    /// Powers the motor, moves until something ends the move, and returns what to report. If the
    /// inputs already end the move, the motor stays off.
    async fn run_powered(&mut self, direction: Direction) -> EventKind {
        // The inputs can have changed since `stop_watch` last looked. Nothing from here to
        // switching on waits, so this is the last chance to see it.
        if let Err(end) = check_inputs(direction, Phase::Preparing) {
            return result(end, 0, None);
        }

        self.direction_pin.set_level(match direction {
            Direction::Feed => PinLevel::High,
            Direction::Retract => PinLevel::Low,
        });

        let mut travel = Travel::new();
        let burst_start_us = Cell::new(None);
        let driver_ready = Signal::<NoopRawMutex, ()>::new();
        let (end, off_us) = {
            // Pinned here and not inside the `select3`, which would drop them, and so clean up
            // the UART and the pulses, before the motor is off.
            let supervising = pin!(supervise_driver(&mut self.driver, &driver_ready));
            let stepping = pin!(async {
                driver_ready.wait().await;
                send_bursts(
                    direction,
                    &mut self.step_channel,
                    &mut travel,
                    &burst_start_us,
                )
                .await
            });
            // Declared last, so that it is also dropped first.
            let mut power = MotorPower::on(&mut self.enable);

            let running = select3(stop_watch(direction, Phase::Powered), supervising, stepping);
            #[cfg(any(feature = "hang-all", feature = "hang-motor"))]
            let running = hang_during(running);
            let ended = running.await;
            let off_us = power.off();

            let end = match ended {
                Either3::First(end) | Either3::Third(end) => end,
                Either3::Second(Err(error)) => End::Failed(error),
            };
            (end, off_us)
        };

        if let Some(start_us) = burst_start_us.get() {
            travel.cut_burst(off_us - start_us);
        }
        let changed_us = INPUTS.lock(Cell::get).changed_us;
        let off_after_us = off_us.saturating_sub(changed_us) as u32;
        result(end, travel.steps(), Some(off_after_us))
    }
}

/// Keeps the motor powered until [`MotorPower::off`] is called or this is dropped.
struct MotorPower<'a> {
    enable: &'a mut Output<'static>,
}

impl<'a> MotorPower<'a> {
    fn on(enable: &'a mut Output<'static>) -> MotorPower<'a> {
        // Before `MOTOR_ON`, so that the watchdog never judges the progress of an earlier move.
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

/// Returns once the inputs say that the move must end.
async fn stop_watch(direction: Direction, phase: Phase) -> End {
    loop {
        if let Err(end) = check_inputs(direction, phase) {
            return end;
        }
        Timer::after(CHECK_PERIOD).await;
    }
}

fn check_inputs(direction: Direction, phase: Phase) -> Result<(), End> {
    let sample = INPUTS.lock(Cell::get);
    check(direction, phase, Instant::now().as_micros(), &sample)
}

/// Lets the powered driver tune itself, signals `ready` and then keeps checking its health.
async fn supervise_driver(
    driver: &mut Driver,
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
    }
}

/// Sends bursts until the inputs or the distance end the move. `burst_start_us` is set while a
/// burst is running.
async fn send_bursts(
    direction: Direction,
    step_channel: &mut TxChannel<'_, Async>,
    travel: &mut Travel,
    burst_start_us: &Cell<Option<u64>>,
) -> End {
    let pulses = [STEP; BURST_STEPS as usize];
    let mut phase = Phase::FirstBurst;
    loop {
        if let Err(end) = check_inputs(direction, phase) {
            return end;
        }
        let Some(steps) = travel.next_burst() else {
            return End::Stopped(StopReason::Limit);
        };
        phase = Phase::Powered;
        report_progress();
        burst_start_us.set(Some(Instant::now().as_micros()));
        step_channel
            .transmit_async(&pulses[..usize::from(steps)])
            .await
            .expect("a burst fits into the channel memory");
        burst_start_us.set(None);
    }
}

fn report_progress() {
    PROGRESS_MS.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
}

/// The event for a move that ended. `off_after_us` is `None` if the motor was never on.
fn result(end: End, steps: u32, off_after_us: Option<u32>) -> EventKind {
    match end {
        End::Stopped(reason) => EventKind::MoveStopped {
            steps,
            reason,
            off_after_us: match reason {
                StopReason::Released | StopReason::OtherButton | StopReason::BufferMoved => {
                    off_after_us
                }
                // No debounced change caused these.
                StopReason::ReleasedEarly | StopReason::Limit => None,
            },
        },
        End::Failed(error) => EventKind::MoveFailed { steps, error },
    }
}

fn emit_now(kind: EventKind) {
    output::emit(Event {
        at_ms: Instant::now().as_millis(),
        kind,
    });
}

/// Runs `running`, but hangs once the motor has been on for [`HANG_AFTER`].
#[cfg(any(feature = "hang-all", feature = "hang-motor"))]
async fn hang_during<T>(running: impl Future<Output = T>) -> T {
    match select(Timer::after(HANG_AFTER), running).await {
        #[cfg(feature = "hang-all")]
        #[expect(clippy::empty_loop, reason = "blocking every task is the purpose")]
        Either::First(()) => loop {},
        #[cfg(not(feature = "hang-all"))]
        Either::First(()) => core::future::pending().await,
        Either::Second(ended) => ended,
    }
}
