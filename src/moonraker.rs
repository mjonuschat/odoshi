//! The few Moonraker messages that the feeder writes and reads.

use core::fmt::{self, Write};

use serde::Deserialize;

use crate::pause::Report;

/// The id of the identify request.
pub const IDENTIFY: u32 = 1;
/// The id of the subscription.
pub const SUBSCRIBE: u32 = 2;
/// The id of the pause request.
pub const PAUSE: u32 = 3;

/// What the printer is doing, as far as it matters here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintState {
    /// No print under way.
    NoPrint,
    /// Printing.
    Printing,
    /// A print is paused.
    Paused,
}

/// Figures about the print. Each is there only if it was sent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    /// The state of the print.
    pub state: Option<PrintState>,
    /// Filament used by the print, in mm, net of retractions.
    pub used_mm: Option<f64>,
    /// Current hotend temperature.
    pub temperature: Option<f64>,
    /// Requested hotend temperature.
    pub target: Option<f64>,
}

/// What a message from Moonraker says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Incoming {
    /// A request worked. A subscription also reports the figures.
    Reply {
        /// The id of the request.
        id: u32,
        /// The figures, if the answer has them.
        stats: Option<Stats>,
    },
    /// A request failed.
    Refused {
        /// The id of the request.
        id: u32,
        /// The error code.
        code: i32,
    },
    /// Figures that changed.
    Status(Stats),
    /// The printer's software is ready.
    KlippyReady,
    /// The printer's software stopped.
    KlippyGone,
    /// Anything else.
    Other,
}

/// Writes the request that names the feeder to Moonraker, with the API key if there is one.
///
/// The key must be free of quotes and backslashes, which [`crate::settings::Settings`] ensures.
pub fn identify(out: &mut impl Write, key: Option<&str>) -> fmt::Result {
    write!(
        out,
        r#"{{"jsonrpc":"2.0","method":"server.connection.identify","id":{IDENTIFY},"params":{{"client_name":"odoshi","version":"{}","type":"other","url":"odoshi""#,
        env!("CARGO_PKG_VERSION")
    )?;
    if let Some(key) = key {
        write!(out, r#","api_key":"{key}""#)?;
    }
    out.write_str("}}")
}

/// Writes the subscription to the state of the print and the filament it has used.
pub fn subscribe(out: &mut impl Write) -> fmt::Result {
    write!(
        out,
        r#"{{"jsonrpc":"2.0","method":"printer.objects.subscribe","id":{SUBSCRIBE},"params":{{"objects":{{"print_stats":["state","filament_used"],"extruder":["temperature","target"]}}}}}}"#
    )
}

/// Writes the pause request.
pub fn pause(out: &mut impl Write) -> fmt::Result {
    write!(
        out,
        r#"{{"jsonrpc":"2.0","method":"printer.print.pause","id":{PAUSE}}}"#
    )
}

/// Puts the figures of single messages together.
#[derive(Debug, Clone, Copy, Default)]
pub struct Printing {
    state: Option<PrintState>,
    used_mm: f64,
    temperature: Option<f64>,
    target: Option<f64>,
}

impl Printing {
    /// Takes in what a message said, and returns the whole picture once the state is known.
    pub fn apply(&mut self, stats: Stats) -> Option<Report> {
        self.temperature = stats.temperature.or(self.temperature);
        self.target = stats.target.or(self.target);
        self.state = stats.state.or(self.state);
        self.used_mm = stats.used_mm.unwrap_or(self.used_mm);
        let used_mm = self.used_mm;
        self.state.map(|state| Report { state, used_mm })
    }
    /// Whether both temperatures are known and the hotend is warm.
    pub fn warm(&self) -> Option<bool> {
        if self.temperature.is_some_and(|t| t.is_finite() && t >= 50.0)
            || self.target.is_some_and(|t| t.is_finite() && t > 0.0)
        {
            return Some(true);
        }
        let (actual, target) = (self.temperature?, self.target?);
        (actual.is_finite() && target.is_finite()).then_some(false)
    }
}

#[derive(Deserialize)]
struct Head<'a> {
    method: Option<&'a str>,
    id: Option<u32>,
    error: Option<Fault>,
}

#[derive(Deserialize)]
struct Fault {
    code: i32,
}

#[derive(Deserialize)]
struct Update<'a> {
    #[serde(borrow)]
    params: (Objects<'a>, f64),
}

#[derive(Deserialize)]
struct Subscribed<'a> {
    #[serde(borrow)]
    result: Status<'a>,
}

#[derive(Deserialize)]
struct Status<'a> {
    #[serde(borrow)]
    status: Objects<'a>,
}

#[derive(Deserialize)]
struct Objects<'a> {
    #[serde(borrow)]
    print_stats: Option<PrintStats<'a>>,
    extruder: Option<Extruder>,
}

#[derive(Deserialize)]
struct Extruder {
    temperature: Option<f64>,
    target: Option<f64>,
}

#[derive(Deserialize)]
struct PrintStats<'a> {
    state: Option<&'a str>,
    filament_used: Option<f64>,
}

fn stats(objects: Objects<'_>) -> Option<Stats> {
    if objects.print_stats.is_none() && objects.extruder.is_none() {
        return None;
    }
    let state = objects
        .print_stats
        .as_ref()
        .and_then(|print| print.state)
        .map(|state| match state {
            "printing" => PrintState::Printing,
            "paused" => PrintState::Paused,
            _ => PrintState::NoPrint,
        });
    Some(Stats {
        state,
        used_mm: objects.print_stats.and_then(|print| print.filament_used),
        temperature: objects.extruder.as_ref().and_then(|e| e.temperature),
        target: objects.extruder.and_then(|e| e.target),
    })
}

/// Reads one message.
pub fn parse(text: &[u8]) -> Incoming {
    let Ok((head, _)) = serde_json_core::from_slice::<Head>(text) else {
        return Incoming::Other;
    };
    match (head.method, head.id, head.error) {
        (Some("notify_status_update"), _, _) => serde_json_core::from_slice::<Update>(text)
            .ok()
            .and_then(|(update, _)| stats(update.params.0))
            .map_or(Incoming::Other, Incoming::Status),
        (Some("notify_klippy_ready"), _, _) => Incoming::KlippyReady,
        (Some("notify_klippy_shutdown" | "notify_klippy_disconnected"), _, _) => {
            Incoming::KlippyGone
        }
        (None, Some(id), Some(fault)) => Incoming::Refused {
            id,
            code: fault.code,
        },
        (None, Some(id), None) => {
            let subscribed = (id == SUBSCRIBE)
                .then(|| serde_json_core::from_slice::<Subscribed>(text).ok())
                .flatten();
            Incoming::Reply {
                id,
                stats: subscribed.and_then(|(answer, _)| stats(answer.result.status)),
            }
        }
        _ => Incoming::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::string::String;

    fn written(write: impl FnOnce(&mut String) -> fmt::Result) -> Value {
        let mut text = String::new();
        write(&mut text).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn parsed(message: Value) -> Incoming {
        parse(message.to_string().as_bytes())
    }

    fn stats(state: Option<PrintState>, used_mm: Option<f64>) -> Stats {
        Stats {
            state,
            used_mm,
            temperature: None,
            target: None,
        }
    }

    #[test]
    fn requests_are_valid_json() {
        let mut identified = written(|out| identify(out, None));
        assert_eq!(
            identified,
            json!({"jsonrpc": "2.0", "method": "server.connection.identify", "id": 1,
                "params": {"client_name": "odoshi", "version": env!("CARGO_PKG_VERSION"),
                    "type": "other", "url": "odoshi"}})
        );
        identified["params"]["api_key"] = json!("abc");
        assert_eq!(written(|out| identify(out, Some("abc"))), identified);
        assert_eq!(
            written(subscribe),
            json!({"jsonrpc": "2.0", "method": "printer.objects.subscribe", "id": 2,
                "params": {"objects": {"print_stats": ["state", "filament_used"], "extruder": ["temperature", "target"]}}})
        );
        assert_eq!(
            written(pause),
            json!({"jsonrpc": "2.0", "method": "printer.print.pause", "id": 3})
        );
    }

    #[test]
    fn the_subscription_answer_gives_state_and_length() {
        let answer = json!({"jsonrpc": "2.0", "id": 2, "result": {"eventtime": 578243.578,
            "status": {"print_stats": {"state": "printing", "filament_used": 1234.5}}}});
        assert_eq!(
            parsed(answer),
            Incoming::Reply {
                id: 2,
                stats: Some(stats(Some(PrintState::Printing), Some(1234.5)))
            }
        );
        for (id, result) in [(1, json!({"connection_id": 1730367696})), (3, json!("ok"))] {
            let answer = json!({"jsonrpc": "2.0", "id": id, "result": result});
            assert_eq!(parsed(answer), Incoming::Reply { id, stats: None });
        }
    }

    #[test]
    fn an_update_with_one_field_leaves_the_other_alone() {
        let update = |fields: Value| {
            json!({"jsonrpc": "2.0", "method": "notify_status_update",
                "params": [{"print_stats": fields}, 578243.578]})
        };
        assert_eq!(
            parsed(update(json!({"filament_used": 7}))),
            Incoming::Status(stats(None, Some(7.0)))
        );
        for (state, expected) in [
            ("printing", PrintState::Printing),
            ("paused", PrintState::Paused),
            ("standby", PrintState::NoPrint),
            ("complete", PrintState::NoPrint),
            ("cancelled", PrintState::NoPrint),
            ("error", PrintState::NoPrint),
        ] {
            assert_eq!(
                parsed(update(json!({"state": state, "message": ""}))),
                Incoming::Status(stats(Some(expected), None))
            );
        }
    }

    #[test]
    fn the_printer_restarting_is_noticed() {
        let notification = |method: &str| json!({"jsonrpc": "2.0", "method": method});
        assert_eq!(
            parsed(notification("notify_klippy_ready")),
            Incoming::KlippyReady
        );
        for method in ["notify_klippy_shutdown", "notify_klippy_disconnected"] {
            assert_eq!(parsed(notification(method)), Incoming::KlippyGone);
        }
    }

    #[test]
    fn an_error_answer_names_its_request() {
        let answer = json!({"jsonrpc": "2.0", "id": 2,
            "error": {"code": 401, "message": "Unauthorized \"x\"", "data": {"a": [1]}}});
        assert_eq!(parsed(answer), Incoming::Refused { id: 2, code: 401 });
    }

    #[test]
    fn partial_updates_build_one_report() {
        let report = |state, used_mm| Some(Report { state, used_mm });
        let mut printing = Printing::default();
        assert_eq!(printing.apply(stats(None, Some(5.0))), None);
        assert_eq!(
            printing.apply(stats(Some(PrintState::Printing), None)),
            report(PrintState::Printing, 5.0)
        );
        assert_eq!(
            printing.apply(stats(None, Some(7.0))),
            report(PrintState::Printing, 7.0)
        );
        assert_eq!(
            printing.apply(stats(Some(PrintState::Paused), None)),
            report(PrintState::Paused, 7.0)
        );
    }

    #[test]
    fn anything_else_is_ignored() {
        for message in [
            json!({"jsonrpc": "2.0", "method": "notify_proc_stat_update",
                "params": [{"moonraker_stats": {"cpu_usage": 1.5}, "network": {}}]}),
            json!({"jsonrpc": "2.0", "method": "notify_gcode_response", "params": ["// ok"]}),
            json!({"jsonrpc": "2.0", "method": "notify_status_update", "params": [{}, 1.0]}),
            json!({"jsonrpc": "2.0", "method": "notify_status_update", "params": "no"}),
            json!([1, 2]),
            json!({"id": "text"}),
        ] {
            assert_eq!(parsed(message.clone()), Incoming::Other, "{message}");
        }
        let whole = br#"{"jsonrpc":"2.0","method":"notify_status_update","params":[{"print_stats":{"state":"paused"}},1.5]}"#;
        for end in 0..whole.len() {
            assert_eq!(parse(&whole[..end]), Incoming::Other);
        }
        assert_eq!(parse(&[0xff, b'{', 0]), Incoming::Other);
    }
    #[test]
    fn hotend_updates_are_combined_and_warm_at_the_threshold() {
        let mut printing = Printing::default();
        let update = |fields: Value| json!({"method":"notify_status_update", "params":[{"extruder": fields}, 1.0]});
        let Incoming::Status(first) = parsed(update(json!({"temperature":49.9,"target":0}))) else {
            panic!()
        };
        printing.apply(first);
        assert_eq!(printing.warm(), Some(false));
        let Incoming::Status(second) = parsed(update(json!({"temperature":50}))) else {
            panic!()
        };
        printing.apply(second);
        assert_eq!(printing.warm(), Some(true));
        let Incoming::Status(third) = parsed(update(json!({"temperature":20,"target":1}))) else {
            panic!()
        };
        printing.apply(third);
        assert_eq!(printing.warm(), Some(true));
    }
}
