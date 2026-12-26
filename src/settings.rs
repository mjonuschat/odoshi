//! What the user sets on the settings page.

use core::fmt::{self, Debug, Formatter, Write};

use crate::web::{BadInput, Decoded, MAX_FORM, decode, string};

/// Moonraker's usual port.
const DEFAULT_PORT: u16 = 7125;

/// The longest length after a spool end, in mm.
const LONGEST_AFTER_MM: u16 = 2000;

/// The most bytes that [`Settings::encode`] writes.
pub const ENCODED: usize = 160;

/// A host name, an address or an API key.
type Text = heapless::String<64>;

/// What happens to a running print when the spool is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpoolEnd {
    /// Pause it, and keep the end of the filament in the gear.
    AtOnce,
    /// Pause it once it has used this many millimetres.
    After(u16),
}

/// The settings of the feeder.
#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    /// Host name or address of the printer. Empty if none is set.
    pub host: Text,
    /// Port of Moonraker.
    pub port: u16,
    /// Empty if there is none.
    key: Text,
    /// What happens when the spool is empty.
    pub spool_end: SpoolEnd,
    /// Cold idle release delay in minutes, or None to never release.
    pub cold_release_minutes: Option<u16>,
    /// Whether a nozzle that is known to be cold is left without refills.
    pub heated_only: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            host: Text::new(),
            port: DEFAULT_PORT,
            key: Text::new(),
            spool_end: SpoolEnd::AtOnce,
            cold_release_minutes: Some(10),
            heated_only: false,
        }
    }
}

impl Debug for Settings {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Settings({:?}, {}, {:?})",
            self.host, self.port, self.spool_end
        )
    }
}

impl Settings {
    /// The API key. Never print it.
    pub fn key(&self) -> Option<&str> {
        (!self.key.is_empty()).then_some(self.key.as_str())
    }

    /// These settings as changed by a form with the fields `host`, `port`, `key`, `spool`,
    /// `length` and, to drop the key, `remove_key`.
    pub fn apply(&self, body: &[u8]) -> Result<Settings, BadInput> {
        if body.len() > MAX_FORM {
            return Err(BadInput);
        }
        const NAMES: [&[u8]; 8] = [
            b"host",
            b"port",
            b"key",
            b"spool",
            b"length",
            b"remove_key",
            b"cold_release",
            b"heated_only",
        ];
        let mut fields: [Option<Decoded>; 8] = Default::default();
        for field in body.split(|&byte| byte == b'&') {
            let equals = field.iter().position(|&byte| byte == b'=');
            let (name, value) = field.split_at(equals.ok_or(BadInput)?);
            let index = NAMES.iter().position(|&known| known == name);
            let slot = &mut fields[index.ok_or(BadInput)?];
            if slot.replace(decode(&value[1..])?).is_some() {
                return Err(BadInput);
            }
        }
        let [
            host,
            port,
            key,
            spool,
            length,
            remove_key,
            cold_release,
            heated_only,
        ] = fields;

        let host = text(host.as_deref(), |byte| {
            byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-'
        })?;
        let new_key = text(key.as_deref(), |byte| byte.is_ascii_alphanumeric())?;
        let port = match port.as_deref() {
            Some([]) => DEFAULT_PORT,
            port => number(port)?,
        };
        let spool_end = match spool.as_deref() {
            Some(b"once") => SpoolEnd::AtOnce,
            Some(b"after") => {
                let length = number(length.as_deref())?;
                if length > LONGEST_AFTER_MM {
                    return Err(BadInput);
                }
                SpoolEnd::After(length)
            }
            _ => return Err(BadInput),
        };
        let remove = match remove_key.as_deref() {
            None => false,
            Some(b"1") => true,
            Some(_) => return Err(BadInput),
        };
        // A key belongs to a printer.
        let key = match (host.is_empty() || remove, new_key.is_empty()) {
            (true, _) => Text::new(),
            (false, true) => self.key.clone(),
            (false, false) => new_key,
        };
        let cold_release_minutes = match cold_release.as_deref() {
            None => self.cold_release_minutes,
            Some(b"never") => None,
            value => Some(number(value)?),
        };
        let heated_only = match heated_only.as_deref() {
            None => self.heated_only,
            Some(b"0") => false,
            Some(b"1") => true,
            Some(_) => return Err(BadInput),
        };
        Ok(Settings {
            cold_release_minutes,
            heated_only,
            host,
            port,
            key,
            spool_end,
        })
    }

    /// Writes the settings as they are stored, and returns the number of bytes.
    pub fn encode(&self, out: &mut [u8; ENCODED]) -> usize {
        let (kind, length) = match self.spool_end {
            SpoolEnd::AtOnce => (0, 0),
            SpoolEnd::After(length) => (1, length),
        };
        let port = self.port.to_le_bytes();
        let end = [kind, length.to_le_bytes()[0], length.to_le_bytes()[1]];
        let cold = self.cold_release_minutes.unwrap_or(0).to_le_bytes();
        let parts: [&[u8]; 8] = [
            &[self.host.len() as u8],
            self.host.as_bytes(),
            &port,
            &[self.key.len() as u8],
            self.key.as_bytes(),
            &end,
            &cold,
            &[u8::from(self.heated_only)],
        ];
        let mut at = 0;
        for part in parts {
            out[at..at + part.len()].copy_from_slice(part);
            at += part.len();
        }
        at
    }

    /// Reads what [`Settings::encode`] has written.
    pub fn decode(bytes: &[u8]) -> Option<Settings> {
        let (host, bytes) = stored_text(bytes)?;
        let (port, bytes) = bytes.split_first_chunk()?;
        let (key, bytes) = stored_text(bytes)?;
        let (end, remaining) = bytes.split_first_chunk::<3>()?;
        let spool_end = match *end {
            [0, _, _] => SpoolEnd::AtOnce,
            [1, low, high] => SpoolEnd::After(u16::from_le_bytes([low, high])),
            _ => return None,
        };
        // Settings stored by earlier builds end before the later fields.
        let minutes = |low, high| {
            core::num::NonZeroU16::new(u16::from_le_bytes([low, high])).map(|n| n.get())
        };
        let (cold_release_minutes, heated_only) = match *remaining {
            [] => (Some(10), false),
            [low, high] => (minutes(low, high), false),
            [low, high, flag @ (0 | 1)] => (minutes(low, high), flag == 1),
            _ => return None,
        };
        Some(Settings {
            cold_release_minutes,
            heated_only,
            host,
            port: u16::from_le_bytes(*port),
            key,
            spool_end,
        })
    }
}

/// A field of at most 64 bytes that are all `allowed`.
fn text(field: Option<&[u8]>, allowed: impl Fn(u8) -> bool) -> Result<Text, BadInput> {
    let field = field.ok_or(BadInput)?;
    if !field.iter().all(|&byte| allowed(byte)) {
        return Err(BadInput);
    }
    let field = core::str::from_utf8(field).map_err(|_| BadInput)?;
    Text::try_from(field).map_err(|_| BadInput)
}

/// A number from 1 to 65535.
fn number(field: Option<&[u8]>) -> Result<u16, BadInput> {
    let field = core::str::from_utf8(field.ok_or(BadInput)?).map_err(|_| BadInput)?;
    let number = field.parse().map_err(|_| BadInput)?;
    if number == 0 {
        return Err(BadInput);
    }
    Ok(number)
}

fn stored_text(bytes: &[u8]) -> Option<(Text, &[u8])> {
    let (&length, rest) = bytes.split_first()?;
    let (text, rest) = rest.split_at_checked(usize::from(length))?;
    let text = core::str::from_utf8(text).ok()?;
    Some((Text::try_from(text).ok()?, rest))
}

/// How the connection to the printer stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrinterLink {
    /// No printer is set.
    NotSetUp,
    /// Trying to reach it.
    Connecting,
    /// Reached, and reporting.
    Connected,
    /// Reached, but its software is not ready.
    NotReady,
    /// It wants an API key, or another one.
    NeedsKey,
    /// Not reachable.
    Unreachable,
}

impl PrinterLink {
    /// What the settings page and the log say.
    pub fn text(self) -> &'static str {
        match self {
            PrinterLink::NotSetUp => "not set up",
            PrinterLink::Connecting => "connecting",
            PrinterLink::Connected => "connected",
            PrinterLink::NotReady => "printer not ready",
            PrinterLink::NeedsKey => "needs an API key",
            PrinterLink::Unreachable => "not reachable",
        }
    }
}

/// Writes what the settings page shows as JSON. The key is not part of it.
pub fn settings_json(settings: &Settings, link: PrinterLink, out: &mut impl Write) -> fmt::Result {
    out.write_str(r#"{"host":"#)?;
    string(&settings.host, out)?;
    let (spool, length) = match settings.spool_end {
        SpoolEnd::AtOnce => ("once", 0),
        SpoolEnd::After(length) => ("after", length),
    };
    write!(
        out,
        r#","port":{},"has_key":{},"spool":"{spool}","length":{length},"cold_release":{},"heated_only":{},"link":"{}"}}"#,
        settings.port,
        settings.key().is_some(),
        settings.cold_release_minutes.unwrap_or(0),
        settings.heated_only,
        link.text()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{format, string::String};

    fn applied(body: &str) -> Result<Settings, BadInput> {
        Settings::default().apply(body.as_bytes())
    }

    const ALL: &str = "host=mainsail.local&port=80&key=abc123&spool=after&length=750";

    #[test]
    fn a_form_sets_everything() {
        let settings = applied(ALL).unwrap();
        assert_eq!(settings.host.as_str(), "mainsail.local");
        assert_eq!(settings.port, 80);
        assert_eq!(settings.key(), Some("abc123"));
        assert_eq!(settings.spool_end, SpoolEnd::After(750));
    }

    #[test]
    fn nothing_is_set_up_at_first() {
        let settings = Settings::default();
        assert_eq!(
            (settings.host.as_str(), settings.port, settings.key()),
            ("", 7125, None)
        );
        assert_eq!(settings.spool_end, SpoolEnd::AtOnce);
        // The page sends every field, also the empty ones.
        assert_eq!(applied("host=&port=&key=&spool=once&length="), Ok(settings));
    }

    #[test]
    fn bad_settings_are_refused() {
        let long = "a".repeat(65);
        let bad = [
            String::new(),
            "host=a".into(),
            "host=a&port=0&key=&spool=once&length=".into(),
            "host=a&port=65536&key=&spool=once&length=".into(),
            "host=a&port=x&key=&spool=once&length=".into(),
            "host=a+b&port=&key=&spool=once&length=".into(),
            "host=a%2Fb&port=&key=&spool=once&length=".into(),
            format!("host={long}&port=&key=&spool=once&length="),
            format!("host=a&port=&key={long}&spool=once&length="),
            "host=a&port=&key=a%22b&spool=once&length=".into(),
            "host=a&port=&key=&spool=later&length=".into(),
            "host=a&port=&key=&spool=after&length=0".into(),
            "host=a&port=&key=&spool=after&length=2001".into(),
            "host=a&port=&key=&spool=after&length=".into(),
            "host=a&port=&key=&spool=once&length=&more=1".into(),
            "host=a&host=b&port=&key=&spool=once&length=".into(),
            "host=a&port=&key=&remove_key=2&spool=once&length=".into(),
        ];
        for body in &bad {
            assert_eq!(applied(body), Err(BadInput), "{body}");
        }
        for end in 0..ALL.len() {
            let _ = applied(&ALL[..end]);
        }
    }

    #[test]
    fn an_empty_key_field_keeps_the_key() {
        let settings = applied(ALL).unwrap();
        let kept = settings
            .apply(b"host=other&port=&key=&spool=once&length=")
            .unwrap();
        assert_eq!((kept.key(), kept.port), (Some("abc123"), 7125));
        let removed = settings
            .apply(b"host=other&port=&key=&remove_key=1&spool=once&length=")
            .unwrap();
        assert_eq!(removed.key(), None);
    }

    #[test]
    fn emptying_the_printer_removes_the_key() {
        let settings = applied(ALL).unwrap();
        let emptied = settings
            .apply(b"host=&port=&key=&spool=once&length=")
            .unwrap();
        assert_eq!(emptied.key(), None);
    }

    #[test]
    fn the_key_is_never_shown() {
        let settings = applied(ALL).unwrap();
        assert!(!format!("{settings:?}").contains("abc123"));
        let mut json = String::new();
        settings_json(&settings, PrinterLink::NeedsKey, &mut json).unwrap();
        assert!(!json.contains("abc123"));
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "host": "mainsail.local", "port": 80, "has_key": true,
                "spool": "after", "length": 750, "cold_release": 10, "heated_only": false, "link": "needs an API key"
            })
        );
    }

    #[test]
    fn settings_survive_encoding() {
        let longest = "a".repeat(64);
        for settings in [
            Settings::default(),
            applied(ALL).unwrap(),
            applied(&format!(
                "host={longest}&port=65535&key={longest}&spool=after&length=2000"
            ))
            .unwrap(),
        ] {
            let mut bytes = [0; ENCODED];
            let length = settings.encode(&mut bytes);
            assert_eq!(Settings::decode(&bytes[..length]), Some(settings.clone()));
            for end in 0..length {
                // Earlier builds stored neither of the last two fields, or only the first.
                let older = match length - end {
                    1 => Some(settings.cold_release_minutes),
                    3 => Some(Some(10)),
                    _ => None,
                };
                let older = older.map(|cold_release_minutes| Settings {
                    cold_release_minutes,
                    ..settings.clone()
                });
                assert_eq!(Settings::decode(&bytes[..end]), older);
            }
        }
    }
    #[test]
    fn the_forms_of_the_settings_page_are_read() {
        // web/src/lib/settings.test.ts checks that the page sends these.
        let first = applied(
            "host=mainsail.local&port=7125&key=&spool=after&length=750&cold_release=never&heated_only=1",
        )
        .unwrap();
        assert_eq!(first.host, "mainsail.local");
        assert_eq!((first.port, first.spool_end), (7125, SpoolEnd::After(750)));
        assert_eq!(
            (first.cold_release_minutes, first.heated_only),
            (None, true)
        );
        let second = first
            .apply(b"host=mainsail.local&port=7125&key=&spool=once&length=&cold_release=10&heated_only=0&remove_key=1")
            .unwrap();
        assert_eq!(second.spool_end, SpoolEnd::AtOnce);
        assert_eq!(
            (second.cold_release_minutes, second.heated_only),
            (Some(10), false)
        );
    }

    #[test]
    fn heated_only_is_off_unless_chosen_and_is_kept() {
        assert!(!Settings::default().heated_only);
        let on = applied(&format!("{ALL}&heated_only=1")).unwrap();
        assert!(on.heated_only);
        let mut bytes = [0; ENCODED];
        let length = on.encode(&mut bytes);
        assert_eq!(Settings::decode(&bytes[..length]), Some(on.clone()));
        // A form without the field keeps it, and settings stored before it have it off.
        assert!(on.apply(ALL.as_bytes()).unwrap().heated_only);
        let older = Settings::decode(&bytes[..length - 1]).unwrap();
        assert!(!older.heated_only);
        assert!(
            !on.apply(format!("{ALL}&heated_only=0").as_bytes())
                .unwrap()
                .heated_only
        );
        assert!(applied(&format!("{ALL}&heated_only=2")).is_err());
    }

    #[test]
    fn cold_release_form_and_storage() {
        let never = applied(&format!("{ALL}&cold_release=never")).unwrap();
        assert_eq!(never.cold_release_minutes, None);
        let mut bytes = [0; ENCODED];
        let len = never.encode(&mut bytes);
        assert_eq!(Settings::decode(&bytes[..len]), Some(never));
        assert_eq!(
            applied(&format!("{ALL}&cold_release=25"))
                .unwrap()
                .cold_release_minutes,
            Some(25)
        );
        assert!(applied(&format!("{ALL}&cold_release=0")).is_err());
    }
}
