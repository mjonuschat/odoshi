//! The connection to the printer, and what the rest of the firmware knows about it.

use core::cell::{Cell, RefCell};
use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_futures::select::{Either3, select, select3};
use embassy_net::dns::DnsQueryType;
use embassy_net::tcp::TcpSocket;
use embassy_net::{IpAddress, Stack};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Ticker, Timer, with_timeout};
use esp_hal::rng::Rng;
use odoshi::link::retry_after_ms;
use odoshi::moonraker::{self, Incoming, PAUSE as PAUSE_ID, Printing, SUBSCRIBE};
use odoshi::pause::Report;
use odoshi::report::{Event, EventKind, PrinterEvent};
use odoshi::settings::{PrinterLink, Settings, SpoolEnd};
use odoshi::websocket::{self, Kind, Reader, Refusal};

use crate::output;

/// The settings as saved.
pub static SETTINGS: Mutex<CriticalSectionRawMutex, RefCell<Option<Settings>>> =
    Mutex::new(RefCell::new(None));

/// Raised when the settings have been saved.
pub static SETTINGS_CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// How the connection to the printer stands.
pub static PRINTER_LINK: Mutex<CriticalSectionRawMutex, Cell<PrinterLink>> =
    Mutex::new(Cell::new(PrinterLink::NotSetUp));

/// What the printer says about its print, or `None` while it cannot be asked.
pub static PRINTER: Mutex<CriticalSectionRawMutex, Cell<Option<Report>>> =
    Mutex::new(Cell::new(None));

/// Known hotend warmth, or None while unavailable.
pub static WARM: Mutex<CriticalSectionRawMutex, Cell<Option<bool>>> = Mutex::new(Cell::new(None));

/// Raised when the printer's address has changed.
pub static PRINTER_CHANGED: AtomicBool = AtomicBool::new(false);

/// Asks for the print to be paused.
pub static PAUSE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Whether the printer confirmed the pause.
pub static ANSWER: Signal<CriticalSectionRawMutex, bool> = Signal::new();

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PING_PERIOD: Duration = Duration::from_secs(10);
const SILENCE_LIMIT: Duration = Duration::from_secs(30);
const RESUBSCRIBE_AFTER: Duration = Duration::from_secs(5);

/// The longest message that is read. Those about the print are far shorter.
const MESSAGE: usize = 4096;

/// The settings, or the defaults while none are saved.
pub fn settings() -> Settings {
    SETTINGS.lock(|settings| settings.borrow().clone().unwrap_or_default())
}

/// What is to happen at the end of a spool.
pub fn spool_end() -> SpoolEnd {
    SETTINGS.lock(|settings| {
        settings
            .borrow()
            .as_ref()
            .map_or(SpoolEnd::AtOnce, |settings| settings.spool_end)
    })
}

/// Whether a nozzle that is known to be cold is left without refills.
pub fn heated_only() -> bool {
    SETTINGS.lock(|settings| settings.borrow().as_ref().is_some_and(|s| s.heated_only))
}

/// Cold idle release delay in minutes, or None if disabled.
pub fn cold_release_minutes() -> Option<u16> {
    SETTINGS.lock(|settings| {
        settings
            .borrow()
            .as_ref()
            .map_or(Some(10), |s| s.cold_release_minutes)
    })
}

/// Puts `settings` into use.
pub fn use_settings(settings: Settings) {
    SETTINGS.lock(|shared| {
        let mut shared = shared.borrow_mut();
        let elsewhere = shared
            .as_ref()
            .is_some_and(|old| (&old.host, old.port) != (&settings.host, settings.port));
        if elsewhere {
            // Cleared here, so that the old printer's figures are not taken for the new one's.
            PRINTER.lock(|printer| printer.set(None));
            WARM.lock(|warm| warm.set(None));
            PRINTER_CHANGED.store(true, Ordering::Relaxed);
        }
        shared.replace(settings);
    });
    SETTINGS_CHANGED.signal(());
}

/// Keeps the connection to the printer that the settings name.
#[embassy_executor::task]
pub async fn printer_task(stack: Stack<'static>) {
    let mut logged = PrinterLink::NotSetUp;
    loop {
        SETTINGS_CHANGED.reset();
        let settings = settings();
        PRINTER.lock(|printer| printer.set(None));
        WARM.lock(|warm| warm.set(None));
        if settings.host.is_empty() {
            set_link(PrinterLink::NotSetUp, &mut logged);
            SETTINGS_CHANGED.wait().await;
        } else {
            select(SETTINGS_CHANGED.wait(), stay(stack, &settings, &mut logged)).await;
        }
    }
}

/// Connects again and again.
async fn stay(stack: Stack<'static>, settings: &Settings, logged: &mut PrinterLink) {
    let mut failures = 0_u32;
    set_link(PrinterLink::Connecting, logged);
    loop {
        stack.wait_config_up().await;
        let mut connected = false;
        // Meant for the connection before this one, and the printer may do something else by now.
        PAUSE.reset();
        let end = session(stack, settings, logged, &mut connected).await;
        PRINTER.lock(|printer| printer.set(None));
        WARM.lock(|warm| warm.set(None));
        set_link(end, logged);
        failures = if connected {
            1
        } else {
            failures.saturating_add(1)
        };
        Timer::after(Duration::from_millis(retry_after_ms(failures))).await;
    }
}

/// One connection, from the address to its end. Returns how to describe the end.
async fn session(
    stack: Stack<'static>,
    settings: &Settings,
    logged: &mut PrinterLink,
    connected: &mut bool,
) -> PrinterLink {
    const GONE: PrinterLink = PrinterLink::Unreachable;

    let Some(address) = resolve(stack, &settings.host).await else {
        return GONE;
    };
    let (mut rx, mut tx) = ([0; 1024], [0; 1024]);
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
    socket.set_timeout(Some(SILENCE_LIMIT));
    let connecting = socket.connect((address, settings.port));
    if !matches!(with_timeout(CONNECT_TIMEOUT, connecting).await, Ok(Ok(()))) {
        return GONE;
    }

    let rng = Rng::new();
    let mut nonce = [0; 16];
    for chunk in nonce.chunks_mut(4) {
        chunk.copy_from_slice(&rng.random().to_le_bytes());
    }
    let mut request = heapless::String::<384>::new();
    let host = &settings.host;
    let written =
        websocket::upgrade_request(&mut request, host, settings.port, settings.key(), nonce);
    if written.is_err() || !write_all(&mut socket, request.as_bytes()).await {
        return GONE;
    }

    let mut buffer = [0; 2560];
    let mut filled = 0;
    let headers = loop {
        let Ok(length @ 1..) = socket.read(&mut buffer[filled..]).await else {
            return GONE;
        };
        filled += length;
        match websocket::upgrade_response(&buffer[..filled]) {
            Ok(Some(headers)) => break headers,
            Ok(None) if filled < buffer.len() => {}
            Err(Refusal::Unauthorized) => return PrinterLink::NeedsKey,
            Ok(None) | Err(Refusal::Other) => return GONE,
        }
    };

    let mut link = Session {
        socket: &mut socket,
        printing: Printing::default(),
        logged,
        connected,
        resubscribe_at: None,
    };
    if !link
        .send(|out| moonraker::identify(out, settings.key()))
        .await
    {
        return GONE;
    }

    // What came after the headers already belongs to the WebSocket.
    let mut reader = Reader::<MESSAGE>::new();
    let mut at = headers;
    let mut heard = Instant::now();
    let mut pings = Ticker::every(PING_PERIOD);
    loop {
        while at < filled {
            let (used, message) = reader.push(&buffer[at..filled]);
            at += used;
            if let Some((kind, payload)) = message
                && let Some(end) = link.take(kind, payload).await
            {
                return end;
            }
        }
        let event = select3(link.socket.read(&mut buffer), PAUSE.wait(), pings.next()).await;
        match event {
            Either3::First(Ok(length @ 1..)) => {
                (at, filled) = (0, length);
                heard = Instant::now();
            }
            Either3::First(_) => return GONE,
            Either3::Second(()) => {
                emit(PrinterEvent::PauseSent);
                if !link.send(moonraker::pause).await {
                    return GONE;
                }
            }
            Either3::Third(()) => {
                if heard.elapsed() > SILENCE_LIMIT || !link.frame(Kind::Ping, &[]).await {
                    return GONE;
                }
                if link.resubscribe_at.is_some_and(|at| Instant::now() >= at) {
                    link.resubscribe_at = None;
                    if !link.send(moonraker::subscribe).await {
                        return GONE;
                    }
                }
            }
        }
    }
}

/// An open WebSocket to Moonraker.
struct Session<'a, 's> {
    socket: &'a mut TcpSocket<'s>,
    printing: Printing,
    logged: &'a mut PrinterLink,
    /// Set once the printer has reported.
    connected: &'a mut bool,
    resubscribe_at: Option<Instant>,
}

impl Session<'_, '_> {
    /// Handles one message. Returns how to describe the end of the connection, if it ends it.
    async fn take(&mut self, kind: Kind, payload: &[u8]) -> Option<PrinterLink> {
        const GONE: Option<PrinterLink> = Some(PrinterLink::Unreachable);
        match kind {
            Kind::Ping if self.frame(Kind::Pong, payload).await => return None,
            Kind::Ping => return GONE,
            Kind::Pong => return None,
            Kind::Close => return GONE,
            Kind::Text => {}
        }
        match moonraker::parse(payload) {
            Incoming::Reply {
                id: moonraker::IDENTIFY,
                ..
            } => {
                if !self.send(moonraker::subscribe).await {
                    return GONE;
                }
            }
            Incoming::Reply {
                id: SUBSCRIBE,
                stats: Some(stats),
            } => {
                self.printing = Printing::default();
                self.publish(stats);
            }
            Incoming::Status(stats) => self.publish(stats),
            Incoming::Reply { id: PAUSE_ID, .. } => {
                emit(PrinterEvent::Paused);
                ANSWER.signal(true);
            }
            Incoming::Refused { id: PAUSE_ID, .. } => {
                emit(PrinterEvent::PauseRefused);
                ANSWER.signal(false);
            }
            Incoming::Refused {
                id: moonraker::IDENTIFY,
                ..
            }
            | Incoming::Refused { code: 401, .. } => return Some(PrinterLink::NeedsKey),
            // Without print figures in the answer, there is nothing to follow yet.
            Incoming::Reply {
                id: SUBSCRIBE,
                stats: None,
            }
            | Incoming::Refused { id: SUBSCRIBE, .. }
            | Incoming::KlippyGone => self.not_ready(),
            Incoming::KlippyReady => {
                self.resubscribe_at = None;
                if !self.send(moonraker::subscribe).await {
                    return GONE;
                }
            }
            _ => {}
        }
        None
    }

    /// The printer's software cannot say anything for now.
    fn not_ready(&mut self) {
        PRINTER.lock(|printer| printer.set(None));
        WARM.lock(|warm| warm.set(None));
        set_link(PrinterLink::NotReady, self.logged);
        self.resubscribe_at = Some(Instant::now() + RESUBSCRIBE_AFTER);
    }

    fn publish(&mut self, stats: moonraker::Stats) {
        // Updates that arrive while the software is not ready are left over from before.
        if self.resubscribe_at.is_some() {
            return;
        }
        let report = self.printing.apply(stats);
        WARM.lock(|warm| warm.set(self.printing.warm()));
        if let Some(report) = report {
            *self.connected = true;
            PRINTER.lock(|printer| printer.set(Some(report)));
            set_link(PrinterLink::Connected, self.logged);
        }
    }

    /// Sends the message that `write` writes.
    async fn send(
        &mut self,
        write: impl FnOnce(&mut heapless::String<320>) -> core::fmt::Result,
    ) -> bool {
        let mut message = heapless::String::new();
        write(&mut message).is_ok() && self.frame(Kind::Text, message.as_bytes()).await
    }

    async fn frame(&mut self, kind: Kind, payload: &[u8]) -> bool {
        let mut out = [0; 336];
        let mask = Rng::new().random().to_le_bytes();
        match websocket::frame(kind, payload, mask, &mut out) {
            Some(length) => write_all(self.socket, &out[..length]).await,
            None => false,
        }
    }
}

/// The address of `host`, which is one already or a name, `.local` included.
async fn resolve(stack: Stack<'static>, host: &str) -> Option<IpAddress> {
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return Some(IpAddress::from(address));
    }
    let query = stack.dns_query(host, DnsQueryType::A);
    let found = with_timeout(CONNECT_TIMEOUT, query).await.ok()?.ok()?;
    found.first().copied()
}

async fn write_all(socket: &mut TcpSocket<'_>, mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        match socket.write(bytes).await {
            Ok(length @ 1..) => bytes = &bytes[length..],
            _ => return false,
        }
    }
    socket.flush().await.is_ok()
}

/// Notes the state of the connection, and logs it if it is new. A try under way is not logged, so
/// that a printer that is off for days does not fill the log.
fn set_link(link: PrinterLink, logged: &mut PrinterLink) {
    PRINTER_LINK.lock(|shared| shared.set(link));
    if link != PrinterLink::Connecting && link != *logged {
        *logged = link;
        emit(PrinterEvent::Link(link));
    }
}

fn emit(event: PrinterEvent) {
    output::emit(Event {
        at_ms: Instant::now().as_millis(),
        kind: EventKind::Printer(event),
    });
}
