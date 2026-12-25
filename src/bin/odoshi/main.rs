#![no_std]
#![no_main]
//! Firmware for the Panda Bamboo Feeder: reports every sensor and button over UART0, stores the
//! same lines in flash and feeds filament to the printer.

mod buzzer;
mod display;
mod driver;
mod flash;
#[cfg(feature = "hang-test")]
mod hang;
mod http;
mod motor;
mod output;
mod printer;
mod saved;
mod storage;
#[cfg(feature = "remote-flash")]
mod update;
mod wifi;

use core::sync::atomic::Ordering;

use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Ticker};
use esp_backtrace as _;
use esp_bootloader_esp_idf::RECLAIMED_MEMORY_SIZE;
use esp_hal::analog::adc::{Adc, AdcConfig, Attenuation};
use esp_hal::clock::CpuClock;
use esp_hal::efuse::base_mac_address;
use esp_hal::gpio::{Input, InputConfig, Level as PinLevel, Output, OutputConfig, Pull};
use esp_hal::peripherals::{ADC1, GPIO, RNG, WIFI};
use esp_hal::ram;
use esp_hal::rng::{Rng, Trng, TrngSource};
use esp_hal::rtc_cntl::SocResetReason;
use esp_hal::spi::master::{Config as SpiConfig, Spi};
use esp_hal::system::reset_reason;
use esp_hal::time::Rate;
use esp_hal::timer::timg::{MwdtStage, TimerGroup};
use esp_hal::uart::{Config as UartConfig, RxConfig, Uart, UartTx};
use esp_radio::wifi::{ControllerConfig, Interface, PowerSaveMode, WifiController};
use esp_rtos::CurrentThreadHandle;
use esp_rtos::embassy::Executor;
use esp_rtos::thread::{Stack, ThreadSpawner};
use odoshi::code::{Codes, Hotspot};
use odoshi::input::{Input as FeederInput, Level};
use odoshi::motion::{InputSample, watchdog_may_feed};
use odoshi::report::{Event, EventKind, RestartReason, WifiEvent};
use odoshi::setup::Setup;
use odoshi::watcher::Watcher;
use odoshi::web::Network;
use static_cell::{ConstStaticCell, StaticCell};

use crate::display::Panel;
use crate::driver::Driver;
use crate::wifi::Radio;

esp_bootloader_esp_idf::esp_app_desc!();

const SAMPLE_PERIOD: Duration = Duration::from_millis(1);

const TICKS_PER_HUB_SAMPLE: u8 = 10;

/// Time without service after which the watchdog restarts the chip.
const WATCHDOG_TIMEOUT: esp_hal::time::Duration = esp_hal::time::Duration::from_secs(1);

const MOTOR_ENABLE_PIN: u32 = 20;

/// Above the threads of the radio, which use up to 23.
const FEEDER_PRIORITY: usize = 24;

const BACKGROUND_PRIORITY: usize = 1;

const BACKGROUND_STACK: usize = 24 * 1024;

/// What [`PANIC_MARKER`] holds after a panic. An unlikely value, because the memory can start out
/// with random content.
const PANICKED: u32 = 0x9A1C_5EED;

/// Tells the next start that this one ended in a panic.
#[ram(unstable(rtc_fast, persistent))]
static mut PANIC_MARKER: u32 = 0;

/// Runs first in a panic, before the report is printed.
#[unsafe(no_mangle)]
fn custom_pre_backtrace() {
    GPIO::regs()
        .out_w1ts()
        // SAFETY: every bit pattern is valid here, and zeros leave their pins alone.
        .write(|w| unsafe { w.bits(1 << MOTOR_ENABLE_PIN) });
    // SAFETY: only one core runs, and the only other access is in `take_restart_reason`, which
    // never resumes after a panic.
    unsafe { (&raw mut PANIC_MARKER).write_volatile(PANICKED) };
}

/// Why this start happened. Clears the panic marker, so it is called only once.
fn take_restart_reason() -> RestartReason {
    // SAFETY: only one core runs, and the only other access is in the panic hook, which never
    // returns here.
    let marker = unsafe {
        let marker = (&raw const PANIC_MARKER).read_volatile();
        (&raw mut PANIC_MARKER).write_volatile(0);
        marker
    };
    if marker == PANICKED {
        return RestartReason::Panic;
    }
    match reset_reason() {
        Some(SocResetReason::ChipPowerOn) => RestartReason::PowerOn,
        Some(
            SocResetReason::CoreMwdt0
            | SocResetReason::CoreMwdt1
            | SocResetReason::CpuMwdt0
            | SocResetReason::CpuMwdt1
            | SocResetReason::CoreRtcWdt
            | SocResetReason::CpuRtcWdt
            | SocResetReason::SysRtcWdt
            | SocResetReason::SysSuperWdt,
        ) => RestartReason::Watchdog,
        _ => RestartReason::Other,
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let mut peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));

    // Motor enable is active low, so it goes high before anything else.
    let motor_enable = Output::new(peripherals.GPIO20, PinLevel::High, OutputConfig::default());
    let motor_step = Output::new(peripherals.GPIO9, PinLevel::Low, OutputConfig::default());
    let motor_dir = Output::new(peripherals.GPIO10, PinLevel::Low, OutputConfig::default());
    // Low keeps the buzzer silent until its task takes over.
    let buzzer = Output::new(peripherals.GPIO1, PinLevel::Low, OutputConfig::default());

    esp_rtos::start(TimerGroup::new(peripherals.TIMG0).timer0);

    let restart_reason = take_restart_reason();
    output::emit(Event {
        at_ms: Instant::now().as_millis(),
        kind: EventKind::Started(restart_reason),
    });
    flash::init(peripherals.FLASH);
    storage::open().await;
    let saved = saved::load().await;
    printer::use_settings(saved::load_settings().await);
    #[cfg(feature = "hang-test")]
    hang::choose();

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

    let open_setup = saved.is_none() && restart_reason == RestartReason::PowerOn;
    wifi::SETUP.lock(|setup| setup.replace(Setup::new(open_setup)));
    let hotspot = new_hotspot(peripherals.RNG, peripherals.ADC1.reborrow());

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
    spawner.spawn(output::serial_task(uart).expect("the serial task is spawned only once"));
    spawner.spawn(storage::store_task().expect("the store task is spawned only once"));

    spawner.spawn(
        buzzer::buzzer_task(peripherals.LEDC, buzzer)
            .expect("the buzzer task is spawned only once"),
    );

    let spi = Spi::new(
        peripherals.SPI2,
        SpiConfig::default().with_frequency(Rate::from_mhz(10)),
    )
    .expect("10 MHz is a valid SPI setting")
    .with_sck(peripherals.GPIO19)
    .with_mosi(peripherals.GPIO8);

    let driver_uart = Uart::new(
        peripherals.UART1,
        UartConfig::default()
            .with_baudrate(driver::BAUD_RATE)
            // Every byte is handed over at once, so a reply is noticed without waiting for a pause.
            .with_rx(RxConfig::default().with_fifo_full_threshold(1)),
    )
    .expect("38400 baud is a valid UART setting")
    .with_tx(peripherals.GPIO11)
    .with_rx(peripherals.GPIO12)
    .into_async();
    spawner.spawn(
        motor::motor_task(
            motor_enable,
            motor_dir,
            motor_step,
            peripherals.RMT,
            (peripherals.RMT_CH0, peripherals.RMT_CH1),
            Driver::new(driver_uart),
            matches!(
                restart_reason,
                RestartReason::Watchdog | RestartReason::Panic
            ),
        )
        .expect("the motor task is spawned only once"),
    );

    let panel = Panel {
        spi,
        select: Output::new(peripherals.GPIO17, PinLevel::High, OutputConfig::default()),
        data: Output::new(peripherals.GPIO18, PinLevel::Low, OutputConfig::default()),
    };
    let wifi = peripherals.WIFI;
    start_background(move |spawner| {
        let codes = Codes::new(hotspot.clone());
        let display = display::display_task(panel, codes);
        spawner.spawn(display.expect("the display task is spawned only once"));
        start_wifi(spawner, wifi, hotspot, saved);
    });

    let mut watcher = Watcher::new(read_levels(&inputs));
    let mut settled = watcher.levels();
    let mut changed_us = 0;
    #[cfg(feature = "hang-test")]
    let mut sampling_hang = hang::SamplingHang::new();

    let mut watchdog = TimerGroup::new(peripherals.TIMG1).wdt;
    watchdog.set_timeout(MwdtStage::Stage0, WATCHDOG_TIMEOUT);
    // This also makes stage 0 reset the whole chip.
    watchdog.enable();

    let mut resync_due = false;
    let mut was_quiet = false;
    let mut ticks_since_hub_sample = 0;
    let mut ticker = Ticker::every(SAMPLE_PERIOD);
    loop {
        ticker.next().await;
        let now = Instant::now();
        let (now_ms, sampled_us) = (now.as_millis(), now.as_micros());
        let levels = read_levels(&inputs);

        ticks_since_hub_sample += 1;
        let hub_raw = (ticks_since_hub_sample == TICKS_PER_HUB_SAMPLE).then(|| {
            ticks_since_hub_sample = 0;
            adc.read_blocking(&mut hub_pin)
                .expect("the hub pin is configured on this ADC")
        });

        let events = watcher.tick(now_ms, levels, hub_raw);
        if watcher.levels() != settled {
            settled = watcher.levels();
            changed_us = sampled_us;
        }
        motor::INPUTS.lock(|inputs| {
            inputs.set(InputSample {
                sampled_us,
                changed_us,
                settled,
            });
        });

        let motor_on = motor::MOTOR_ON.load(Ordering::Relaxed);
        let progress_ms = motor::PROGRESS_MS.load(Ordering::Relaxed);
        // Cut to 32 bits like `progress_ms`, so that their difference stays right after a wrap.
        if watchdog_may_feed(now_ms as u32, motor_on, progress_ms) {
            watchdog.feed();
        }

        #[cfg(feature = "hang-test")]
        sampling_hang.check(motor_on, now).await;

        let quiet = motor::QUIET.load(Ordering::Relaxed);
        if was_quiet && !quiet {
            // Shows where the buffer ended up.
            resync_due = true;
        }
        was_quiet = quiet;

        for event in events {
            if quiet && is_buffer_change(&event) {
                continue;
            }
            if !output::emit(event) {
                resync_due = true;
            }
        }

        // `resync` counts its snapshot as printed, so it is called only when there is room for it.
        if resync_due
            && output::has_room()
            && let Some(snapshot) = watcher.resync(now_ms)
            && output::emit(snapshot)
        {
            resync_due = false;
        }
    }
}

/// Runs the tasks that `init` spawns in a thread of their own. Everything else can interrupt them at
/// any time, so that neither requests from the network nor drawing hold up the feeder.
fn start_background(init: impl FnOnce(Spawner) + Send + 'static) {
    static STACK: ConstStaticCell<Stack<BACKGROUND_STACK>> = ConstStaticCell::new(Stack::new());
    static EXECUTOR: StaticCell<Executor> = StaticCell::new();

    CurrentThreadHandle::get().set_priority(FEEDER_PRIORITY);
    ThreadSpawner::from_static(STACK.take())
        .with_name("background")
        .with_priority(BACKGROUND_PRIORITY)
        .spawn(|| EXECUTOR.init(Executor::new()).run(init))
        .detach();
}

/// Starts the radio and everything that uses it. Without a radio, the feeder works as usual.
fn start_wifi(spawner: Spawner, wifi: WIFI<'static>, hotspot: Hotspot, saved: Option<Network>) {
    // Used by the radio only, which needs more than the memory left over from the bootloader.
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: RECLAIMED_MEMORY_SIZE);
    esp_alloc::heap_allocator!(size: 64 * 1024);

    let controller = WifiController::new(wifi, ControllerConfig::default());
    let Ok(mut controller) = controller else {
        wifi::SETUP.lock(|setup| setup.borrow_mut().disable());
        return wifi::emit(WifiEvent::NoRadio);
    };
    // Saving power would make the pages slow. It works without, so a failure does not matter.
    let _ = controller.set_power_saving(PowerSaveMode::None);

    let seed = || {
        let rng = Rng::new();
        u64::from(rng.random()) << 32 | u64::from(rng.random())
    };
    let (home, home_runner) = http::home(Interface::station(), seed());
    let (own, own_runner) = http::own(Interface::access_point(), seed());

    const ONCE: &str = "every network task is spawned as often as it may be";
    spawner.spawn(http::stack_task(home_runner).expect(ONCE));
    spawner.spawn(http::stack_task(own_runner).expect(ONCE));
    for _ in 0..http::SERVERS {
        spawner.spawn(http::status_server(home).expect(ONCE));
        spawner.spawn(http::setup_server(own).expect(ONCE));
    }
    spawner.spawn(http::dhcp_task(own).expect(ONCE));
    spawner.spawn(http::dns_task(own).expect(ONCE));
    spawner.spawn(wifi::phones_task().expect(ONCE));
    spawner.spawn(printer::printer_task(home).expect(ONCE));
    #[cfg(feature = "remote-flash")]
    spawner.spawn(update::update_task(home).expect(ONCE));
    let radio = Radio::new(controller, home, hotspot, saved);
    spawner.spawn(wifi::wifi_task(radio).expect(ONCE));
}

/// Makes the feeder's own Wi-Fi with a new password.
fn new_hotspot(rng: RNG<'static>, adc: ADC1<'_>) -> Hotspot {
    // Without a source of noise, the numbers could be guessed. The ADC is free again afterwards.
    let source = TrngSource::new(rng, adc);
    let mut random = [0; 10];
    let trng = Trng::try_new().expect("the source of noise is on");
    trng.read(&mut random);
    drop(trng);
    drop(source);

    let mac = base_mac_address();
    let mac = mac.as_bytes().try_into().expect("the address has 6 bytes");
    Hotspot::new(mac, random)
}

fn is_buffer_change(event: &Event) -> bool {
    matches!(
        event.kind,
        EventKind::Changed(FeederInput::Outlet1 | FeederInput::Outlet2, _)
    )
}

fn read_levels(inputs: &[Input<'_>; FeederInput::COUNT]) -> [Level; FeederInput::COUNT] {
    inputs
        .each_ref()
        .map(|input| Level::from_is_high(input.is_high()))
}
