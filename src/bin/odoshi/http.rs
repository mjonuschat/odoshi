//! The network stacks, the web servers, and what phones need in the feeder's own Wi-Fi.

use alloc::string::String;
use core::cell::{Cell, RefCell};
use core::fmt::{self, Display, Formatter};
use core::net::Ipv4Addr;

use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use embassy_time::{Duration, Timer, with_timeout};
use esp_radio::wifi::Interface;
use leasehund::DhcpServer;
use odoshi::code::SETUP_URL;
#[cfg(feature = "no-feed-test")]
use odoshi::feeder::State;
#[cfg(feature = "no-feed-test")]
use odoshi::moonraker::PrintState;
use odoshi::settings::settings_json;
use odoshi::web::{
    APP_PAGE, MAX_FORM, NOTICES, Network, TOUCH_ICON, networks_json, setup_json, status_json,
};
use picoserve::request::{Path, Request};
use picoserve::response::fs::File;
use picoserve::response::{Content, IntoResponse, Redirect, Response, ResponseWriter, StatusCode};
#[cfg(feature = "no-feed-test")]
use picoserve::routing::post;
use picoserve::routing::{PathRouterService, get, get_service};
use picoserve::{ResponseSent, Router, Timeouts};
use static_cell::StaticCell;

use crate::saved::SettingsError;
use crate::update::Upload;
use crate::{motor, printer, saved, wifi};

/// The feeder's address in its own Wi-Fi.
const ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 168, 33, 1);

const HTTP_PORT: u16 = 80;
const DNS_PORT: u16 = 53;

/// Servers for the home network, which is how many connections can be open at the same time. A
/// browser takes several, some of them only in reserve, and is refused when none is left.
pub const HOME_SERVERS: usize = 4;

/// Servers for the feeder's own Wi-Fi, which one phone uses.
pub const OWN_SERVERS: usize = 2;

/// DHCP, DNS in both directions, the connection to the printer and the servers, with one to spare.
const SOCKETS: usize = HOME_SERVERS + 4;

/// Room for a request with its headers and a form.
const REQUEST_SIZE: usize = 1024 + MAX_FORM;

/// Bytes on their way to the browser. With fewer, a large page takes long.
const SEND_BUFFER: usize = 4096;

/// Room for the list of networks, so that writing it does not ask for memory again and again.
const NETWORKS_SIZE: usize = 2048;

const SCAN_TIMEOUT: Duration = Duration::from_secs(10);

const SERVER: picoserve::Config = picoserve::Config::new(Timeouts {
    // Short, because a connection in reserve takes the place of one that is needed.
    start_read_request: Duration::from_secs(2),
    persistent_start_read_request: Duration::from_secs(1),
    read_request: Duration::from_secs(5),
    write: Duration::from_secs(10),
});

/// Makes the stack for the home network, which asks the router for an address.
pub fn home(interface: Interface, seed: u64) -> (Stack<'static>, Runner<'static, Interface>) {
    static RESOURCES: StaticCell<StackResources<SOCKETS>> = StaticCell::new();
    embassy_net::new(
        interface,
        embassy_net::Config::dhcpv4(Default::default()),
        RESOURCES.init(StackResources::new()),
        seed,
    )
}

/// Makes the stack for the feeder's own Wi-Fi.
pub fn own(interface: Interface, seed: u64) -> (Stack<'static>, Runner<'static, Interface>) {
    static RESOURCES: StaticCell<StackResources<SOCKETS>> = StaticCell::new();
    embassy_net::new(
        interface,
        embassy_net::Config::ipv4_static(StaticConfigV4 {
            address: Ipv4Cidr::new(ADDRESS, 24),
            gateway: None,
            dns_servers: Default::default(),
        }),
        RESOURCES.init(StackResources::new()),
        seed,
    )
}

/// Runs a network stack.
#[embassy_executor::task(pool_size = 2)]
pub async fn stack_task(mut runner: Runner<'static, Interface>) {
    runner.run().await;
}

/// Gives phones an address.
#[embassy_executor::task]
pub async fn dhcp_task(stack: Stack<'static>) {
    let mut server = DhcpServer::<8, 1>::new(
        ADDRESS,
        Ipv4Addr::new(255, 255, 255, 0),
        ADDRESS,
        ADDRESS,
        Ipv4Addr::new(192, 168, 33, 10),
        Ipv4Addr::new(192, 168, 33, 17),
    );
    loop {
        // Returns only if the port is taken, which it is not.
        let _ = server.run(stack).await;
        Timer::after_secs(1).await;
    }
}

/// Answers every name with the feeder's address. So a phone that checks for internet access
/// reaches the feeder, which makes it open the setup page.
#[embassy_executor::task]
pub async fn dns_task(stack: Stack<'static>) {
    const TTL: core::time::Duration = core::time::Duration::from_secs(60);

    let (mut rx_meta, mut tx_meta) = ([PacketMetadata::EMPTY; 4], [PacketMetadata::EMPTY; 4]);
    let (mut rx, mut tx) = ([0; 1024], [0; 1024]);
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    socket.bind(DNS_PORT).expect("nothing else uses the port");

    let (mut request, mut reply) = ([0; 512], [0; 512]);
    loop {
        let Ok((length, sender)) = socket.recv_from(&mut request).await else {
            continue;
        };
        let answer = edge_captive::reply(&request[..length], &ADDRESS.octets(), TTL, &mut reply);
        if let Ok(length) = answer {
            // The phone asks again if this is lost.
            let _ = socket.send_to(&reply[..length], sender).await;
        }
    }
}

/// Serves Wi-Fi setup. For the feeder's own Wi-Fi only.
#[embassy_executor::task(pool_size = OWN_SERVERS)]
pub async fn setup_server(stack: Stack<'static>) {
    let app = Router::from_service(ToSetupPage)
        .route(
            "/networks",
            get(async || networks()).post(async || {
                wifi::SCANNED.reset();
                wifi::SCAN.signal(());
                let _ = with_timeout(SCAN_TIMEOUT, wifi::SCANNED.wait()).await;
                networks()
            }),
        )
        .route(
            "/wifi",
            get_service(app_page()).post(async |form: Form| join(&form)),
        )
        .route("/licenses", get_service(notices()))
        .route(
            "/setup",
            get(async || {
                let view = wifi::SETUP.lock(|setup: &RefCell<_>| setup.borrow().view());
                json(view, |view, out| setup_json(view.as_ref(), out))
            }),
        );
    serve(&app, stack).await;
}

/// Serves the status and the settings. For the home network.
#[embassy_executor::task(pool_size = HOME_SERVERS)]
pub async fn status_server(stack: Stack<'static>) {
    let app_page = app_page();
    let app = Router::new()
        .route("/", get_service(app_page.clone()))
        .route(
            "/status",
            get(async || {
                let status = motor::STATUS.lock(|status: &RefCell<_>| status.borrow().clone());
                json(status, |status, out| status_json(status, out))
            }),
        )
        .route(
            "/settings",
            get_service(app_page.clone()).post(async |form: Form| save(&form)),
        )
        .route(
            "/apple-touch-icon.png",
            get_service(File::with_content_type("image/png", TOUCH_ICON)),
        )
        .route(
            "/settings.json",
            get(async || {
                let link = printer::PRINTER_LINK.lock(Cell::get);
                json((printer::settings(), link), |(settings, link), out| {
                    settings_json(settings, *link, out)
                })
            }),
        )
        .route("/update", get_service(app_page).post_service(Upload))
        .route("/version", get(async || env!("CARGO_PKG_VERSION")))
        .route("/licenses", get_service(notices()));
    #[cfg(feature = "no-feed-test")]
    let app = app.route("/no-feed-test", post(async || bench_test()));
    serve(&app, stack).await;
}

/// Asks for the bench test, which is refused while the printer is not known to be idle or the
/// feeder is not feeding by itself. It sends the printer no pause.
#[cfg(feature = "no-feed-test")]
fn bench_test() -> impl IntoResponse {
    let idle = printer::PRINTER
        .lock(Cell::get)
        .is_some_and(|report| report.state == PrintState::NoPrint);
    let automatic =
        motor::STATUS.lock(|status: &RefCell<_>| status.borrow().state == State::Automatic);
    let status = if idle && automatic {
        motor::NO_FEED_TEST.store(true, core::sync::atomic::Ordering::Relaxed);
        StatusCode::OK
    } else {
        StatusCode::CONFLICT
    };
    Response::new(status, "")
}

type Form = heapless::Vec<u8, MAX_FORM>;

async fn serve<P: picoserve::routing::PathRouter>(app: &Router<P>, stack: Stack<'static>) {
    let mut request = [0; REQUEST_SIZE];
    let (mut rx, mut tx) = ([0; 1024], [0; SEND_BUFFER]);
    picoserve::Server::new(app, &SERVER, &mut request)
        .listen_and_serve("web", stack, HTTP_PORT, &mut rx, &mut tx)
        .await;
}

/// The page, which shows what its address asks for. The browser asks whether its copy is still good,
/// and gets the page only if it is not.
fn app_page() -> File {
    File::with_content_type_and_headers(
        File::MIME_HTML,
        APP_PAGE,
        &[("Content-Encoding", "gzip"), ("Cache-Control", "no-cache")],
    )
}

/// The license notices. They work in the feeder's own Wi-Fi too.
fn notices() -> File {
    File::with_content_type_and_headers(
        "text/plain; charset=utf-8",
        NOTICES,
        &[("Content-Encoding", "gzip"), ("Cache-Control", "no-cache")],
    )
}

/// Something that is written as JSON while it is sent, so that it needs no buffer.
struct Json<T, F>(T, F);

impl<T, F: Fn(&T, &mut Formatter<'_>) -> fmt::Result> Display for Json<T, F> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.1(&self.0, f)
    }
}

impl<T, F: Fn(&T, &mut Formatter<'_>) -> fmt::Result> Content for Json<T, F> {
    fn content_type(&self) -> &'static str {
        "application/json"
    }

    fn content_length(&self) -> usize {
        format_args!("{self}").content_length()
    }

    async fn write_content<W: picoserve::io::Write>(self, writer: W) -> Result<(), W::Error> {
        format_args!("{self}").write_content(writer).await
    }
}

fn json<T>(value: T, write: impl Fn(&T, &mut Formatter<'_>) -> fmt::Result) -> impl IntoResponse {
    Response::ok(Json(value, write)).with_header("Cache-Control", "no-store")
}

/// The networks that the last search found.
///
/// Written out here, because the server copies what it is given many times over on the stack, which
/// has no room for that many lists.
fn networks() -> impl IntoResponse {
    let text = wifi::FOUND.lock(|found: &RefCell<_>| {
        let mut text = String::new();
        // Without memory the text stays empty, and the page offers to search again.
        if text.try_reserve(NETWORKS_SIZE).is_ok() {
            let _ = networks_json(&found.borrow(), &mut text);
        }
        text
    });
    Response::ok(text)
        .with_content_type("application/json")
        .with_header("Cache-Control", "no-store")
}

/// Hands a network to the radio, which tries it after this answer is out.
fn join(form: &[u8]) -> impl IntoResponse + use<> {
    let open = wifi::SETUP.lock(|setup: &RefCell<_>| setup.borrow().is_open());
    let status = match Network::parse(form) {
        Ok(network) if open => {
            wifi::TRY.signal(network);
            StatusCode::OK
        }
        Ok(_) => StatusCode::FORBIDDEN,
        Err(_) => StatusCode::BAD_REQUEST,
    };
    Response::new(status, "")
}

/// Saves what the settings page sends.
fn save(form: &[u8]) -> impl IntoResponse + use<> {
    let status = match printer::settings().apply(form) {
        Ok(settings) => match saved::save_settings(&settings) {
            Ok(()) => {
                printer::use_settings(settings);
                StatusCode::OK
            }
            Err(SettingsError::Moving) => StatusCode::CONFLICT,
            Err(SettingsError::Failed) => StatusCode::INTERNAL_SERVER_ERROR,
        },
        Err(_) => StatusCode::BAD_REQUEST,
    };
    Response::new(status, "")
}

/// Sends every other request to the setup page.
struct ToSetupPage;

impl PathRouterService for ToSetupPage {
    async fn call_path_router_service<
        R: picoserve::io::Read,
        W: ResponseWriter<Error = R::Error>,
    >(
        &self,
        (): &(),
        (): (),
        _path: Path<'_>,
        request: Request<'_, R>,
        response_writer: W,
    ) -> Result<ResponseSent, W::Error> {
        Redirect::to(SETUP_URL)
            .write_to(request.body_connection.finalize().await?, response_writer)
            .await
    }
}
