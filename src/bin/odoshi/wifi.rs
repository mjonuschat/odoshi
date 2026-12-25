//! Owns the radio: joins the home network, and runs the feeder's own Wi-Fi during setup.

use core::cell::{Cell, RefCell};
use core::convert::Infallible;
use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use embassy_futures::select::{Either4, select, select4};
use embassy_net::Stack;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_radio::wifi::ap::AccessPointConfig;
use esp_radio::wifi::scan::ScanConfig;
use esp_radio::wifi::sta::StationConfig;
use esp_radio::wifi::{
    AuthenticationMethod, AuthenticationMethodConfig, Config, ConnectionError, DisconnectReason,
    Password, Ssid, WifiController,
};
use esp_wifi_sys_esp32s3::include::{esp_wifi_ap_get_sta_list, wifi_sta_list_t};
use odoshi::code::Hotspot;
use odoshi::link::{Link, retry_after_ms};
use odoshi::report::{Event, EventKind, WifiEvent};
use odoshi::setup::{JoinError, Name, Setup};
use odoshi::web::{Found, MAX_FOUND, Network, tidy};

use crate::{output, saved};

type Shared<T> = Mutex<CriticalSectionRawMutex, T>;

/// The connection to the home network.
pub static LINK: Shared<Cell<Link>> = Mutex::new(Cell::new(Link::None));

/// Wi-Fi setup. The motor task keeps it up to date.
pub static SETUP: Shared<RefCell<Setup>> = Mutex::new(RefCell::new(Setup::new(false)));

/// What the last search has found.
pub static FOUND: Shared<RefCell<heapless::Vec<Found, MAX_FOUND>>> =
    Mutex::new(RefCell::new(heapless::Vec::new()));

/// Whether the feeder's own Wi-Fi is to be on.
pub static HOTSPOT_WANTED: AtomicBool = AtomicBool::new(false);

/// Phones that have joined the feeder's own Wi-Fi.
pub static PHONES: AtomicUsize = AtomicUsize::new(0);

/// A network to try, from the setup page.
pub static TRY: Signal<CriticalSectionRawMutex, Network> = Signal::new();

/// Asks for a new search.
pub static SCAN: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Raised after every search.
pub static SCANNED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Tries to join before the network counts as failed, because a single one can miss.
const ATTEMPTS: u8 = 3;

const JOIN_TIMEOUT: Duration = Duration::from_secs(15);
const ADDRESS_TIMEOUT: Duration = Duration::from_secs(15);
const LEAVE_TIMEOUT: Duration = Duration::from_secs(2);

/// Lets the setup page receive its answer before the radio may change channels.
const ANSWER_TIME: Duration = Duration::from_secs(1);

const POLL_PERIOD: Duration = Duration::from_millis(100);
const PHONES_PERIOD: Duration = Duration::from_millis(500);
const ADDRESS_CHECK_PERIOD: Duration = Duration::from_secs(10);
const MAX_PHONES: u16 = 4;

/// The radio and what it is used for.
pub struct Radio {
    controller: WifiController<'static>,
    /// The network stack in the home network.
    home: Stack<'static>,
    hotspot: Hotspot,
    saved: Option<Network>,
    hotspot_on: bool,
    /// Failed tries in a row to join the saved network.
    failures: u32,
    retry_at: Instant,
    last_event: Option<WifiEvent>,
}

impl Radio {
    /// Uses `controller`, which runs as a station, to join `saved`.
    pub fn new(
        controller: WifiController<'static>,
        home: Stack<'static>,
        hotspot: Hotspot,
        saved: Option<Network>,
    ) -> Radio {
        if saved.is_some() {
            set_link(Link::Connecting);
        }
        let mut radio = Radio {
            controller,
            home,
            hotspot,
            saved,
            hotspot_on: false,
            failures: 0,
            retry_at: Instant::now(),
            last_event: None,
        };
        // The radio must know the saved network before the first try to join it.
        let saved = radio.saved.clone();
        if !radio.configure(false, saved.as_ref()) {
            radio.report(WifiEvent::NoRadio);
        }
        radio
    }

    /// Switches the feeder's own Wi-Fi. This restarts the radio.
    async fn switch_hotspot(&mut self, on: bool) {
        if on {
            TRY.reset();
            self.scan().await;
            // Filament can have gone in meanwhile.
            if !HOTSPOT_WANTED.load(Ordering::Relaxed) {
                return;
            }
        }
        if self.configure(on, self.saved.clone().as_ref()) {
            self.hotspot_on = on;
            self.failures = 0;
            self.retry_at = Instant::now();
        } else {
            self.report(WifiEvent::NoRadio);
            Timer::after_secs(5).await;
        }
    }

    /// Sets the radio up for joining `network`, and for the feeder's own Wi-Fi if `hotspot` is set.
    fn configure(&mut self, hotspot: bool, network: Option<&Network>) -> bool {
        // Staying on the channel of the home network keeps phones from being thrown out.
        let channel = match self.controller.is_connected() {
            true => self.controller.channel().map_or(1, |(channel, _)| channel),
            false => 1,
        };
        let config = station(network).and_then(|station| {
            if hotspot {
                let own = access_point(&self.hotspot, channel)?;
                Some(Config::AccessPointStation(station, own))
            } else {
                Some(Config::Station(station))
            }
        });
        config.is_some_and(|config| self.controller.set_config(&config).is_ok())
    }

    /// Searches for networks.
    async fn scan(&mut self) {
        if !self.controller.is_connected() {
            self.leave().await;
        }
        let config = ScanConfig::default().with_max(MAX_FOUND);
        if let Ok(networks) = self.controller.scan_async(&config).await {
            let mut found = heapless::Vec::new();
            for network in networks {
                let name = core::str::from_utf8(network.ssid.as_bytes()).unwrap_or("");
                // Neither can fail: a name has at most 32 bytes, and no more networks were asked for.
                let _ = found.push(Found {
                    name: Name::try_from(name).unwrap_or_default(),
                    locked: network.auth_method != Some(AuthenticationMethod::None),
                    signal: network.signal_strength,
                });
            }
            tidy(&mut found);
            FOUND.lock(|shared| shared.replace(found));
        }
        SCANNED.signal(());
    }

    /// Ends a connection, or a try that was abandoned.
    async fn leave(&mut self) {
        let _ = with_timeout(LEAVE_TIMEOUT, self.controller.disconnect_async()).await;
    }

    /// Joins the configured network and waits for an address.
    async fn join(&mut self) -> Result<Ipv4Addr, JoinError> {
        // Without this, an address from an earlier connection could count as the new one.
        let _ = with_timeout(LEAVE_TIMEOUT, self.home.wait_config_down()).await;

        let mut error = JoinError::NoConnection;
        for _ in 0..ATTEMPTS {
            match with_timeout(JOIN_TIMEOUT, self.controller.connect_async()).await {
                Ok(Ok(_)) => {
                    let _ = with_timeout(ADDRESS_TIMEOUT, self.home.wait_config_up()).await;
                    if let Some(address) = self.address() {
                        return Ok(address);
                    }
                    error = JoinError::NoConnection;
                }
                Ok(Err(ConnectionError::Failed(info))) => error = join_error(info.reason),
                Ok(Err(_)) | Err(_) => error = JoinError::NoConnection,
            }
            self.leave().await;
            if error == JoinError::WrongPassword {
                break;
            }
        }
        Err(error)
    }

    fn address(&self) -> Option<Ipv4Addr> {
        self.home.config_v4().map(|config| config.address.address())
    }

    /// Keeps the feeder in its saved network.
    async fn stay_home(&mut self) -> Infallible {
        if self.saved.is_none() {
            set_link(Link::None);
            // Nothing to do until setup brings a network, which ends this future from outside.
            core::future::pending::<()>().await;
        }
        loop {
            if self.controller.is_connected() {
                self.watch_connection().await;
                set_link(Link::Lost);
                self.report(WifiEvent::Lost);
                self.retry_at = Instant::now();
            }
            // Searching again and again would throw phones out of the feeder's own Wi-Fi.
            if self.hotspot_on && self.failures > 0 {
                core::future::pending::<()>().await;
            }
            Timer::at(self.retry_at).await;
            match self.join().await {
                Ok(address) => {
                    self.failures = 0;
                    self.online(address);
                }
                Err(error) => {
                    self.failures = self.failures.saturating_add(1);
                    let wait = Duration::from_millis(retry_after_ms(self.failures));
                    self.retry_at = Instant::now() + wait;
                    set_link(Link::Lost);
                    self.report(WifiEvent::Failed(error));
                }
            }
        }
    }

    /// Returns when the connection or its address is gone.
    async fn watch_connection(&mut self) {
        loop {
            let gone = self.controller.wait_for_disconnect_async();
            if with_timeout(ADDRESS_CHECK_PERIOD, gone).await.is_ok() {
                return;
            }
            match self.address() {
                Some(address) => self.online(address),
                None => return self.leave().await,
            }
        }
    }

    /// Tries a network from the setup page, and saves it if it works.
    async fn try_network(&mut self, network: Network) {
        SETUP.lock(|setup| setup.borrow_mut().trying(network.name().clone()));
        set_link(Link::Connecting);
        self.report(WifiEvent::Trying);
        Timer::after(ANSWER_TIME).await;

        self.leave().await;
        let mut result = if self.configure(true, Some(&network)) {
            self.join().await
        } else {
            Err(JoinError::NoConnection)
        };
        if result.is_ok() && saved::save(&network).await.is_err() {
            self.report(WifiEvent::NotSaved);
            result = Err(JoinError::NoConnection);
        }
        match result {
            Ok(address) => {
                self.saved = Some(network);
                self.failures = 0;
                self.online(address);
            }
            Err(error) => {
                self.leave().await;
                self.configure(true, self.saved.clone().as_ref());
                self.failures = self.failures.max(1);
                set_link(match self.saved {
                    Some(_) => Link::Lost,
                    None => Link::None,
                });
                self.report(WifiEvent::Failed(error));
            }
        }
        let now_ms = Instant::now().as_millis();
        SETUP.lock(|setup| setup.borrow_mut().finished(now_ms, result));
    }

    fn online(&mut self, address: Ipv4Addr) {
        set_link(Link::Online(address));
        self.report(WifiEvent::Online(address));
    }

    /// Logs `event`, unless it was the last one too. A router that is away for weeks would
    /// otherwise fill the log.
    fn report(&mut self, event: WifiEvent) {
        if self.last_event.replace(event) != Some(event) {
            emit(event);
        }
    }
}

/// Logs `event`.
pub fn emit(event: WifiEvent) {
    output::emit(Event {
        at_ms: Instant::now().as_millis(),
        kind: EventKind::Wifi(event),
    });
}

/// Does everything that the radio is needed for.
#[embassy_executor::task]
pub async fn wifi_task(mut radio: Radio) {
    loop {
        let wanted = HOTSPOT_WANTED.load(Ordering::Relaxed);
        if wanted != radio.hotspot_on {
            radio.switch_hotspot(wanted).await;
            continue;
        }
        let work = select4(
            hotspot_wanted(!wanted),
            TRY.wait(),
            SCAN.wait(),
            radio.stay_home(),
        );
        match work.await {
            Either4::First(()) => {}
            Either4::Second(network) => {
                // Setup closes when filament goes in, and then the try is over.
                select(hotspot_wanted(false), radio.try_network(network)).await;
            }
            Either4::Third(()) => {
                select(hotspot_wanted(false), radio.scan()).await;
            }
        }
    }
}

/// Counts the phones in the feeder's own Wi-Fi.
#[embassy_executor::task]
pub async fn phones_task() {
    loop {
        PHONES.store(count_phones(), Ordering::Relaxed);
        Timer::after(PHONES_PERIOD).await;
    }
}

fn count_phones() -> usize {
    // SAFETY: the list consists of numbers only, for which zero is valid.
    let mut list: wifi_sta_list_t = unsafe { core::mem::zeroed() };
    // SAFETY: the call only fills the list. While the feeder's own Wi-Fi is off, it fails.
    let result = unsafe { esp_wifi_ap_get_sta_list(&raw mut list) };
    if result == 0 {
        usize::try_from(list.num).unwrap_or(0)
    } else {
        0
    }
}

async fn hotspot_wanted(on: bool) {
    while HOTSPOT_WANTED.load(Ordering::Relaxed) != on {
        Timer::after(POLL_PERIOD).await;
    }
}

fn set_link(link: Link) {
    LINK.lock(|shared| shared.set(link));
}

fn station(network: Option<&Network>) -> Option<StationConfig> {
    let Some(network) = network else {
        return Some(StationConfig::default());
    };
    let authentication = match network.password() {
        "" => AuthenticationMethodConfig::Open,
        // Also joins networks with WPA3.
        password => AuthenticationMethodConfig::Wpa2Personal(Password::try_from(password).ok()?),
    };
    let ssid = Ssid::try_from(network.name().as_str()).ok()?;
    Some(
        StationConfig::default()
            .with_ssid(ssid)
            .with_authentication(authentication),
    )
}

fn access_point(hotspot: &Hotspot, channel: u8) -> Option<AccessPointConfig> {
    let password = Password::try_from(hotspot.password.as_str()).ok()?;
    Some(
        AccessPointConfig::default()
            .with_ssid(Ssid::try_from(hotspot.name.as_str()).ok()?)
            .with_authentication(AuthenticationMethodConfig::Wpa2Personal(password))
            .with_channel(channel)
            .with_max_connections(MAX_PHONES),
    )
}

fn join_error(reason: DisconnectReason) -> JoinError {
    match reason {
        DisconnectReason::FourWayHandshakeTimeout
        | DisconnectReason::HandshakeTimeout
        | DisconnectReason::AuthenticationFailed => JoinError::WrongPassword,
        DisconnectReason::NoAccessPointFound
        | DisconnectReason::NoAccessPointFoundWithCompatibleSecurity
        | DisconnectReason::NoAccessPointFoundInAuthmodeThreshold
        | DisconnectReason::NoAccessPointFoundInRssiThreshold => JoinError::NotFound,
        _ => JoinError::NoConnection,
    }
}
