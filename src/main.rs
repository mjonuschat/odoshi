#![no_std]
#![no_main]
//! Watch-only firmware for the Panda Bamboo Feeder: reports every sensor and button over UART0 and
//! keeps the motor disabled.

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Ticker};
use esp_backtrace as _;
use esp_hal::Async;
use esp_hal::analog::adc::{Adc, AdcConfig, Attenuation};
use esp_hal::gpio::{Input, InputConfig, Level as PinLevel, Output, OutputConfig, Pull};
use esp_hal::timer::timg::TimerGroup;
use esp_hal::uart::{Config as UartConfig, UartTx};
use odoshi::START_LINE;
use odoshi::input::{Input as FeederInput, Level};
use odoshi::report::{Event, format_dropped, format_line};
use odoshi::watcher::Watcher;

esp_bootloader_esp_idf::esp_app_desc!();

const SAMPLE_PERIOD: Duration = Duration::from_millis(1);

const TICKS_PER_HUB_SAMPLE: u8 = 10;

static EVENTS: Channel<CriticalSectionRawMutex, Event, 64> = Channel::new();

/// Events lost to a full queue since the last `dropped` line.
static DROPPED: AtomicU32 = AtomicU32::new(0);

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());

    // Motor enable is active low, so it goes high before anything else. All four stay bound for as
    // long as the firmware runs.
    let _motor_enable = Output::new(peripherals.GPIO20, PinLevel::High, OutputConfig::default());
    let _motor_step = Output::new(peripherals.GPIO9, PinLevel::Low, OutputConfig::default());
    let _motor_dir = Output::new(peripherals.GPIO10, PinLevel::Low, OutputConfig::default());
    let _buzzer = Output::new(peripherals.GPIO1, PinLevel::Low, OutputConfig::default());

    esp_rtos::start(TimerGroup::new(peripherals.TIMG0).timer0);

    let pull_up = InputConfig::default().with_pull(Pull::Up);
    // In the order of `FeederInput::ALL`.
    let inputs = [
        Input::new(peripherals.GPIO14, pull_up),
        Input::new(peripherals.GPIO21, pull_up),
        Input::new(peripherals.GPIO47, pull_up),
        Input::new(peripherals.GPIO48, pull_up),
        Input::new(peripherals.GPIO5, pull_up),
        Input::new(peripherals.GPIO2, pull_up),
        Input::new(peripherals.GPIO3, pull_up),
        Input::new(peripherals.GPIO13, pull_up),
    ];

    let mut adc_config = AdcConfig::new();
    let mut hub_pin = adc_config.enable_pin(peripherals.GPIO4, Attenuation::_11dB);
    let mut adc = Adc::new(peripherals.ADC1, adc_config).expect("the ADC configuration is valid");

    let uart = UartTx::new(
        peripherals.UART0,
        UartConfig::default().with_baudrate(115_200),
    )
    .expect("115200 baud is a valid UART setting")
    .with_tx(peripherals.GPIO43)
    .into_async();
    spawner.spawn(serial_task(uart).expect("the serial task is spawned only once"));

    let mut watcher = Watcher::new(read_levels(&inputs));
    let mut resync_due = false;
    let mut ticks_since_hub_sample = 0;
    let mut ticker = Ticker::every(SAMPLE_PERIOD);
    loop {
        ticker.next().await;
        let now_ms = Instant::now().as_millis();
        let levels = read_levels(&inputs);

        ticks_since_hub_sample += 1;
        let hub_raw = (ticks_since_hub_sample == TICKS_PER_HUB_SAMPLE).then(|| {
            ticks_since_hub_sample = 0;
            adc.read_blocking(&mut hub_pin)
                .expect("the hub pin is configured on this ADC")
        });

        for event in watcher.tick(now_ms, levels, hub_raw) {
            if EVENTS.try_send(event).is_err() {
                DROPPED.fetch_add(1, Ordering::Relaxed);
                resync_due = true;
            }
        }

        // `resync` counts its snapshot as printed, so it is called only when there is room for it.
        if resync_due
            && EVENTS.free_capacity() >= 1
            && let Some(snapshot) = watcher.resync(now_ms)
            && EVENTS.try_send(snapshot).is_ok()
        {
            resync_due = false;
        }
    }
}

fn read_levels(inputs: &[Input<'_>; FeederInput::COUNT]) -> [Level; FeederInput::COUNT] {
    inputs
        .each_ref()
        .map(|input| Level::from_is_high(input.is_high()))
}

#[embassy_executor::task]
async fn serial_task(mut uart: UartTx<'static, Async>) {
    write_all(&mut uart, START_LINE).await;
    loop {
        let event = EVENTS.receive().await;
        let dropped = DROPPED.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            write_all(&mut uart, &format_dropped(dropped)).await;
        }
        write_all(&mut uart, &format_line(&event)).await;
    }
}

/// Sends all of `text`, which can take several writes because one may accept only a part.
async fn write_all(uart: &mut UartTx<'static, Async>, text: &str) {
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        let sent = uart
            .write_async(rest)
            .await
            .expect("UART writes do not fail");
        rest = &rest[sent..];
    }
}
