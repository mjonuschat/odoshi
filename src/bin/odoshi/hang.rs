//! Hangs on purpose while the motor is on, to try out what switches it off then.
//!
//! After power-on, the first run of the motor hangs everything, the second only the motor task and
//! the third only the sampling loop. Each hang ends in a restart. Later runs are normal. With
//! filament in the feeder and the buffer at rest, a press of Load starts each of the three.

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::ram;

const EVERYTHING: u32 = 0;
const MOTOR_TASK: u32 = 1;
const SAMPLING: u32 = 2;

/// How long the motor is on before the hang.
const HANG_AFTER: Duration = Duration::from_millis(500);

/// Hangs since power-on. Survives the restarts that end them.
#[ram(unstable(rtc_fast, persistent))]
static mut HANGS: u32 = 0;

/// The value of [`HANGS`] when this start began, so that a hang does not bring on the next one.
static CURRENT: AtomicU32 = AtomicU32::new(0);

/// Chooses the hang for this start. Call it once, before the tasks are spawned.
pub fn choose() {
    // SAFETY: only one core runs, and nothing else accesses the static before the tasks start.
    CURRENT.store(
        unsafe { (&raw const HANGS).read_volatile() },
        Ordering::Relaxed,
    );
}

fn count(hang: u32) {
    // SAFETY: only one core runs, and only one of the three hangs is chosen per start.
    unsafe { (&raw mut HANGS).write_volatile(hang + 1) };
}

/// Awaits `running`, the powered part of a run, or hangs in its place.
pub async fn during<T>(running: impl Future<Output = T>) -> T {
    let hang = CURRENT.load(Ordering::Relaxed);
    if hang != EVERYTHING && hang != MOTOR_TASK {
        return running.await;
    }
    match select(Timer::after(HANG_AFTER), running).await {
        Either::First(()) => {
            count(hang);
            if hang == EVERYTHING {
                #[expect(clippy::empty_loop, reason = "blocking every task is the purpose")]
                loop {}
            }
            core::future::pending().await
        }
        Either::Second(ended) => ended,
    }
}

/// Hangs the sampling loop once the motor has been on for [`HANG_AFTER`].
pub struct SamplingHang {
    motor_on_since: Option<Instant>,
}

impl SamplingHang {
    pub fn new() -> SamplingHang {
        SamplingHang {
            motor_on_since: None,
        }
    }

    /// Call it on every pass of the sampling loop.
    pub async fn check(&mut self, motor_on: bool, now: Instant) {
        if !motor_on || CURRENT.load(Ordering::Relaxed) != SAMPLING {
            self.motor_on_since = None;
        } else if now - *self.motor_on_since.get_or_insert(now) >= HANG_AFTER {
            count(SAMPLING);
            core::future::pending::<()>().await;
        }
    }
}
