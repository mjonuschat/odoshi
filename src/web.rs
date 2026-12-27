//! The feeder's web pages, the JSON behind them, and checks on what they send.

use core::fmt::{self, Debug, Formatter, Write};

use crate::feeder::State;
use crate::pause::Print;
use crate::screen::View;
use crate::setup::{JoinError, Name, SetupView};

/// The page for the status, the settings, updates and Wi-Fi setup, which shows the one that its
/// address asks for.
///
/// Compressed with gzip. Built from `web/` by `scripts/build-web.sh`.
pub const APP_PAGE: &[u8] = include_bytes!("pages/app.html.gz");

/// The license notices of the firmware and the page, as plain text.
///
/// Compressed with gzip. Built by `scripts/build-web.sh`.
pub const NOTICES: &[u8] = include_bytes!("pages/notices.txt.gz");

/// The icon for the home screen of a phone.
pub const TOUCH_ICON: &[u8] = include_bytes!("pages/apple-touch-icon.png");

/// The most bytes a form may have. A longer one cannot be valid.
pub const MAX_FORM: usize = 512;

/// The most networks that a search reports.
pub const MAX_FOUND: usize = 20;

/// A password for Wi-Fi, up to the 63 characters that WPA allows.
pub type Password = heapless::String<63>;

/// What was sent is not a valid network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadInput;

/// A network to join.
#[derive(Clone, PartialEq, Eq)]
pub struct Network {
    name: Name,
    password: Password,
}

impl Network {
    /// Checks a name of 1 to 32 bytes and a password, which is empty for an open network and
    /// otherwise has 8 to 63 printable ASCII characters.
    pub fn new(name: &str, password: &str) -> Result<Network, BadInput> {
        let printable = password.bytes().all(|byte| (b' '..=b'~').contains(&byte));
        if name.is_empty() || !printable || (1..8).contains(&password.len()) {
            return Err(BadInput);
        }
        Ok(Network {
            name: Name::try_from(name).map_err(|_| BadInput)?,
            password: Password::try_from(password).map_err(|_| BadInput)?,
        })
    }

    /// Reads a form with exactly the fields `name` and `password`.
    pub fn parse(body: &[u8]) -> Result<Network, BadInput> {
        if body.len() > MAX_FORM {
            return Err(BadInput);
        }
        let (mut name, mut password) = (None, None);
        for field in body.split(|&byte| byte == b'&') {
            let equals = field.iter().position(|&byte| byte == b'=');
            let (key, value) = field.split_at(equals.ok_or(BadInput)?);
            let slot = match key {
                b"name" => &mut name,
                b"password" => &mut password,
                _ => return Err(BadInput),
            };
            if slot.replace(decode(&value[1..])?).is_some() {
                return Err(BadInput);
            }
        }
        let text = |field: Option<Decoded>| {
            String::from_utf8(field.ok_or(BadInput)?).map_err(|_| BadInput)
        };
        Network::new(&text(name)?, &text(password)?)
    }

    /// The name.
    pub fn name(&self) -> &Name {
        &self.name
    }

    /// The password. Never print it.
    pub fn password(&self) -> &str {
        &self.password
    }
}

impl Debug for Network {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Network({:?})", self.name)
    }
}

/// A decoded field. The longest valid one has 64 bytes.
pub(crate) type Decoded = heapless::Vec<u8, 64>;
type String = heapless::String<64>;

pub(crate) fn decode(value: &[u8]) -> Result<Decoded, BadInput> {
    let mut decoded = Decoded::new();
    let mut bytes = value.iter();
    let digit = |byte: Option<&u8>| char::from(*byte?).to_digit(16);
    while let Some(&byte) = bytes.next() {
        let byte = match byte {
            b'+' => b' ',
            b'%' => {
                let high = digit(bytes.next()).ok_or(BadInput)?;
                let low = digit(bytes.next()).ok_or(BadInput)?;
                (high * 16 + low) as u8
            }
            byte => byte,
        };
        decoded.push(byte).map_err(|_| BadInput)?;
    }
    Ok(decoded)
}

/// A network that a search has found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The name.
    pub name: Name,
    /// Whether it needs a password.
    pub locked: bool,
    /// Signal strength in dBm.
    pub signal: i8,
}

/// Drops hidden networks, keeps each name once with its best signal, and sorts by signal.
pub fn tidy(found: &mut heapless::Vec<Found, MAX_FOUND>) {
    found.sort_unstable_by_key(|network| core::cmp::Reverse(network.signal));
    let mut index = 0;
    while index < found.len() {
        let name = &found[index].name;
        if name.is_empty() || found[..index].iter().any(|earlier| earlier.name == *name) {
            found.remove(index);
        } else {
            index += 1;
        }
    }
}

/// What the status page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The state of the feeder.
    pub state: State,
    /// What the display shows, or would show if it were on.
    pub view: View,
    /// Whether Inlet 1 sees filament.
    pub inlet: bool,
    /// Whether Inlet 2 sees filament.
    pub gear: bool,
    /// How full the buffer is, from 0 to 5.
    pub buffer: u8,
    /// How the print fares, if the feeder has let one down.
    pub print: Option<Print>,
}

/// Writes `status` as JSON. Says nothing about the feeder's own Wi-Fi except that it is open.
pub fn status_json(status: &Status, out: &mut impl Write) -> fmt::Result {
    let state = match status.state {
        State::Empty => "empty",
        State::Parking => "parking",
        State::Ready => "ready",
        State::Loading => "loading",
        State::Automatic => "automatic",
        State::Unloading => "unloading",
        State::EndHeld => "end-held",
    };
    write!(out, r#"{{"state":"{state}","title":"#)?;
    match &status.view {
        View::Status { title, .. } => {
            string(title, out)?;
            out.write_str(r#","lines":["#)?;
        }
        View::Message { title, lines } => {
            string(title, out)?;
            out.write_str(r#","lines":["#)?;
            for (index, line) in lines.iter().filter(|line| !line.is_empty()).enumerate() {
                if index > 0 {
                    out.write_char(',')?;
                }
                string(line, out)?;
            }
        }
        View::Ready => out.write_str(r#""READY","lines":["#)?,
        View::Updating { .. } => out.write_str(r#""UPDATING","lines":["#)?,
        View::Setup(_) => {
            out.write_str(r#""Wi-Fi setup","lines":["See the feeder's screen""#)?;
        }
    }
    let Status {
        inlet,
        gear,
        buffer,
        print,
        ..
    } = status;
    let print = match print {
        None => "null",
        Some(Print::Pausing) => r#""pausing""#,
        Some(Print::Paused) => r#""paused""#,
        Some(Print::NotPaused) => r#""not paused""#,
    };
    write!(
        out,
        r#"],"inlet":{inlet},"gear":{gear},"buffer":{buffer},"print":{print}}}"#
    )
}

/// Writes the networks of a search as JSON.
pub fn networks_json(found: &[Found], out: &mut impl Write) -> fmt::Result {
    out.write_str(r#"{"networks":["#)?;
    for (index, network) in found.iter().enumerate() {
        out.write_str(if index > 0 {
            r#",{"name":"#
        } else {
            r#"{"name":"#
        })?;
        string(&network.name, out)?;
        let Found { locked, signal, .. } = network;
        write!(out, r#","locked":{locked},"signal":{signal}}}"#)?;
    }
    out.write_str("]}")
}

/// Writes how joining a network goes as JSON.
pub fn setup_json(view: Option<&SetupView>, out: &mut impl Write) -> fmt::Result {
    match view {
        None => out.write_str(r#"{"stage":"closed"}"#),
        Some(SetupView::JoinCode | SetupView::PageCode | SetupView::Text) => {
            out.write_str(r#"{"stage":"waiting"}"#)
        }
        Some(SetupView::Connecting(_)) => out.write_str(r#"{"stage":"connecting"}"#),
        Some(SetupView::Connected(address)) => {
            write!(out, r#"{{"stage":"connected","address":"{address}"}}"#)
        }
        Some(SetupView::Failed(error)) => {
            let reason = match error {
                JoinError::WrongPassword => "password",
                JoinError::NotFound => "missing",
                JoinError::NoConnection => "connection",
            };
            write!(out, r#"{{"stage":"failed","reason":"{reason}"}}"#)
        }
    }
}

/// Writes `text` as a JSON string that is harmless even inside HTML.
pub(crate) fn string(text: &str, out: &mut impl Write) -> fmt::Result {
    out.write_char('"')?;
    for c in text.chars() {
        match c {
            '"' | '\\' => write!(out, "\\{c}")?,
            '<' | '\0'..='\x1f' | '\x7f' => write!(out, "\\u{:04x}", u32::from(c))?,
            c => out.write_char(c)?,
        }
    }
    out.write_char('"')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::string::String;

    #[test]
    fn notices_are_compressed() {
        assert_eq!(NOTICES[..2], [0x1f, 0x8b]);
    }

    fn parsed(write: impl FnOnce(&mut String) -> fmt::Result) -> Value {
        let mut text = String::new();
        write(&mut text).unwrap();
        assert!(!text.contains('<'));
        serde_json::from_str(&text).unwrap()
    }

    fn found(name: &str, signal: i8) -> Found {
        Found {
            name: Name::try_from(name).unwrap(),
            locked: true,
            signal,
        }
    }

    #[test]
    fn forms_are_decoded() {
        for (body, name, password) in [
            ("name=Home&password=secret123", "Home", "secret123"),
            (
                "password=a%2Bb+c%26d%3D%25&name=My+Net",
                "My Net",
                "a+b c&d=%",
            ),
            ("name=K%C3%BCche&password=", "Küche", ""),
            ("name=a%3Bb%3A%22&password=12345678", "a;b:\"", "12345678"),
        ] {
            let network = Network::parse(body.as_bytes()).unwrap();
            assert_eq!(
                (network.name().as_str(), network.password()),
                (name, password)
            );
        }
        let longest = format!("name={}&password={}", "n".repeat(32), "p".repeat(63));
        assert!(Network::parse(longest.as_bytes()).is_ok());
    }

    #[test]
    fn bad_forms_are_refused() {
        let bad = [
            String::new(),
            "name=Home".into(),
            "password=secret123".into(),
            "name=&password=secret123".into(),
            "name=Home&password=1234567".into(),
            "name=Home&password=secret123&name=Other".into(),
            "name=Home&password=secret123&more=1".into(),
            "name=Home&password=secret%0a123".into(),
            "name=Home&password=geh%C3%A4use1".into(),
            "name=Home&password=secret12%".into(),
            "name=Home&password=secret12%4".into(),
            "name=Home&password=secret12%zz".into(),
            "name=%FF&password=secret123".into(),
            format!("name={}&password=secret123", "n".repeat(33)),
            format!("name=Home&password={}", "p".repeat(64)),
            format!("name=Home&password={}", "p".repeat(5_000)),
        ];
        for body in bad {
            assert_eq!(Network::parse(body.as_bytes()), Err(BadInput), "{body}");
        }
        let valid = b"name=K%C3%BCche&password=secret%21123";
        for end in 0..valid.len() {
            let _ = Network::parse(&valid[..end]);
        }
    }

    #[test]
    fn the_password_is_never_printed() {
        let network = Network::new("Home", "secret123").unwrap();
        assert_eq!(format!("{network:?}"), "Network(\"Home\")");
    }

    #[test]
    fn found_networks_are_tidied() {
        let mut networks = heapless::Vec::new();
        for (name, signal) in [("B", -70), ("", -20), ("A", -80), ("B", -40), ("C", -60)] {
            networks.push(found(name, signal)).unwrap();
        }
        tidy(&mut networks);
        assert_eq!(
            networks,
            [found("B", -40), found("C", -60), found("A", -80)]
        );
    }

    #[test]
    fn json_is_escaped() {
        let name = "\"<script>\\\n\u{7f}ü";
        let networks = [found(name, -40), found("Home", -50)];
        assert_eq!(
            parsed(|out| networks_json(&networks, out)),
            json!({"networks": [
                {"name": name, "locked": true, "signal": -40},
                {"name": "Home", "locked": true, "signal": -50},
            ]})
        );
        assert_eq!(
            parsed(|out| networks_json(&[], out)),
            json!({"networks": []})
        );
    }

    #[test]
    fn the_status_matches_the_screen() {
        for view in crate::screen::every_view() {
            let (title, lines) = match &view {
                View::Status { title, .. } => (*title, json!([])),
                View::Ready => ("READY", json!([])),
                View::Message { title, lines } => {
                    let shown: Vec<_> = lines.iter().filter(|line| !line.is_empty()).collect();
                    (*title, json!(shown))
                }
                View::Updating { .. } => ("UPDATING", json!([])),
                View::Setup(_) => ("Wi-Fi setup", json!(["See the feeder's screen"])),
            };
            let status = Status {
                state: State::Ready,
                view,
                inlet: true,
                gear: false,
                buffer: 3,
                print: None,
            };
            // The sensors are there whatever covers them on the display.
            assert_eq!(
                parsed(|out| status_json(&status, out)),
                json!({"state": "ready", "title": title, "lines": lines, "inlet": true,
                    "gear": false, "buffer": 3, "print": null})
            );
        }
    }

    #[test]
    fn the_status_says_how_the_print_fares() {
        for (print, name) in [
            (Print::Pausing, "pausing"),
            (Print::Paused, "paused"),
            (Print::NotPaused, "not paused"),
        ] {
            let status = Status {
                state: State::Ready,
                view: View::Updating { percent: 0 },
                inlet: false,
                gear: false,
                buffer: 0,
                print: Some(print),
            };
            assert_eq!(parsed(|out| status_json(&status, out))["print"], name);
        }
    }

    #[test]
    fn the_result_of_setup_has_a_stage() {
        let address = core::net::Ipv4Addr::new(192, 168, 1, 42);
        for (view, expected) in [
            (None, json!({"stage": "closed"})),
            (Some(SetupView::PageCode), json!({"stage": "waiting"})),
            (
                Some(SetupView::Connecting(Name::new())),
                json!({"stage": "connecting"}),
            ),
            (
                Some(SetupView::Connected(address)),
                json!({"stage": "connected", "address": "192.168.1.42"}),
            ),
            (
                Some(SetupView::Failed(JoinError::WrongPassword)),
                json!({"stage": "failed", "reason": "password"}),
            ),
            (
                Some(SetupView::Failed(JoinError::NotFound)),
                json!({"stage": "failed", "reason": "missing"}),
            ),
            (
                Some(SetupView::Failed(JoinError::NoConnection)),
                json!({"stage": "failed", "reason": "connection"}),
            ),
        ] {
            assert_eq!(parsed(|out| setup_json(view.as_ref(), out)), expected);
        }
    }
}
