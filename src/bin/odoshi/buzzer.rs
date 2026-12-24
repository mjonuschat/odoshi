//! Beeps in a task of its own, so that the motor and the sampling never wait for it.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer};
use esp_hal::gpio::{DriveMode, Output};
use esp_hal::ledc::channel::{self, ChannelIFace};
use esp_hal::ledc::timer::{self, LSClockSource, TimerIFace};
use esp_hal::ledc::{LSGlobalClkSource, Ledc, LowSpeed};
use esp_hal::peripherals::LEDC;
use esp_hal::time::Rate;

/// Asks for three beeps. A signal that arrives during the beeps is kept and answered afterwards.
pub static BEEP: Signal<CriticalSectionRawMutex, ()> = Signal::new();

const BEEPS: u8 = 3;

/// Also the length of the silence after each beep.
const BEEP_TIME: Duration = Duration::from_millis(200);

/// As loud as the stock firmware.
const DUTY_PERCENT: u8 = 4;

/// Serves [`BEEP`]. The duty is 0 between beeps, which keeps the pin low.
#[embassy_executor::task]
pub async fn buzzer_task(ledc: LEDC<'static>, pin: Output<'static>) {
    let mut ledc = Ledc::new(ledc);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut tone = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    tone.configure(timer::config::Config {
        duty: timer::config::Duty::Duty10Bit,
        clock_source: LSClockSource::APBClk,
        frequency: Rate::from_khz(1),
    })
    .expect("1 kHz is within the range of the timer");
    let mut buzzer = ledc.channel(channel::Number::Channel0, pin);
    buzzer
        .configure(channel::config::Config {
            timer: &tone,
            duty_pct: 0,
            drive_mode: DriveMode::PushPull,
        })
        .expect("the timer is configured");

    loop {
        BEEP.wait().await;
        for _ in 0..BEEPS {
            for duty_percent in [DUTY_PERCENT, 0] {
                buzzer
                    .set_duty(duty_percent)
                    .expect("the duty is at most 100 %");
                Timer::after(BEEP_TIME).await;
            }
        }
    }
}
