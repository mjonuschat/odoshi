//! The client side of a WebSocket, as far as Moonraker needs it.

use core::fmt::{self, Write};

/// The most bytes that the answer to the upgrade may have.
const LONGEST_ANSWER: usize = 2048;

/// The most bytes a ping, a pong or a close may carry.
const CONTROL: usize = 125;

/// Why the server did not switch to WebSocket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// It wants an API key.
    Unauthorized,
    /// Anything else.
    Other,
}

/// What a message is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Text, here always JSON.
    Text,
    /// Wants a [`Kind::Pong`] with the same content.
    Ping,
    /// Answers a ping.
    Pong,
    /// The other side ends the connection.
    Close,
}

/// Writes the request that turns an HTTP connection into a WebSocket.
pub fn upgrade_request(
    out: &mut impl Write,
    host: &str,
    port: u16,
    key: Option<&str>,
    nonce: [u8; 16],
) -> fmt::Result {
    write!(
        out,
        "GET /websocket HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: "
    )?;
    base64(&nonce, out)?;
    out.write_str("\r\nSec-WebSocket-Version: 13\r\n")?;
    if let Some(key) = key {
        write!(out, "X-Api-Key: {key}\r\n")?;
    }
    out.write_str("\r\n")
}

fn base64(bytes: &[u8], out: &mut impl Write) -> fmt::Result {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let mut group = [0; 4];
        group[1..=chunk.len()].copy_from_slice(chunk);
        let group = u32::from_be_bytes(group);
        for digit in 0..4 {
            if digit <= chunk.len() {
                let index = (group >> (18 - 6 * digit)) & 63;
                out.write_char(char::from(DIGITS[index as usize]))?;
            } else {
                out.write_char('=')?;
            }
        }
    }
    Ok(())
}

/// Reads the answer to [`upgrade_request`] in what has arrived so far.
///
/// `None` while the headers are incomplete, and otherwise how many bytes they take. Whatever
/// follows them belongs to the WebSocket.
pub fn upgrade_response(bytes: &[u8]) -> Result<Option<usize>, Refusal> {
    let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
        return match bytes.len() > LONGEST_ANSWER {
            true => Err(Refusal::Other),
            false => Ok(None),
        };
    };
    match bytes.get(..12) {
        Some(b"HTTP/1.1 101") => Ok(Some(end + 4)),
        Some(b"HTTP/1.1 401") => Err(Refusal::Unauthorized),
        _ => Err(Refusal::Other),
    }
}

/// The frame under way.
#[derive(Debug, Clone, Copy)]
struct Frame {
    first: u8,
    left: u64,
    mask: Option<[u8; 4]>,
    /// Position in the payload, for the mask.
    at: usize,
}

/// Puts the messages together from the bytes of the server. Messages longer than `N` are skipped.
#[derive(Debug)]
pub struct Reader<const N: usize> {
    header: heapless::Vec<u8, 14>,
    frame: Option<Frame>,
    message: heapless::Vec<u8, N>,
    control: heapless::Vec<u8, CONTROL>,
    /// The message under way is not wanted: it is too long or not text.
    skip: bool,
    /// The message has been handed out and is to be cleared.
    done: bool,
}

impl<const N: usize> Default for Reader<N> {
    fn default() -> Reader<N> {
        Reader::new()
    }
}

impl<const N: usize> Reader<N> {
    /// At the start of a message.
    pub const fn new() -> Reader<N> {
        Reader {
            header: heapless::Vec::new(),
            frame: None,
            message: heapless::Vec::new(),
            control: heapless::Vec::new(),
            skip: false,
            done: false,
        }
    }

    /// Takes in `bytes` until a message is finished. Returns how many it used, and the message.
    /// The rest is to be passed in again.
    pub fn push(&mut self, bytes: &[u8]) -> (usize, Option<(Kind, &[u8])>) {
        if core::mem::take(&mut self.done) {
            self.message.clear();
        }
        let mut used = 0;
        while used < bytes.len() {
            let finished = match self.frame {
                None => {
                    // Cannot overflow: a frame begins at the latest after 14 bytes.
                    let _ = self.header.push(bytes[used]);
                    used += 1;
                    self.begin()
                }
                Some(mut frame) => {
                    let left = usize::try_from(frame.left).unwrap_or(usize::MAX);
                    let take = left.min(bytes.len() - used);
                    self.store(&mut frame, &bytes[used..used + take]);
                    used += take;
                    frame.left -= take as u64;
                    self.frame = Some(frame);
                    None
                }
            };
            if let Some(kind) = finished.or_else(|| self.end()) {
                let payload = match kind {
                    Kind::Text => {
                        self.done = true;
                        &self.message[..]
                    }
                    _ => &self.control[..],
                };
                return (used, Some((kind, payload)));
            }
        }
        (used, None)
    }

    /// Starts the frame once its header is complete.
    fn begin(&mut self) -> Option<Kind> {
        let &[first, second, ref rest @ ..] = self.header.as_slice() else {
            return None;
        };
        let extended = match second & 0x7f {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let mask = if second & 0x80 != 0 { 4 } else { 0 };
        if rest.len() < extended + mask {
            return None;
        }
        let (length, mask) = rest.split_at(extended);
        let left = match extended {
            0 => u64::from(second & 0x7f),
            _ => length
                .iter()
                .fold(0, |sum, &byte| sum << 8 | u64::from(byte)),
        };
        self.frame = Some(Frame {
            first,
            left,
            mask: mask.try_into().ok(),
            at: 0,
        });
        match first & 0x0f {
            // A continuation belongs to the message under way.
            0 => {}
            1 => {
                self.message.clear();
                self.skip = false;
            }
            2..8 => self.skip = true,
            _ => self.control.clear(),
        }
        self.header.clear();
        None
    }

    /// Keeps the next part of the payload.
    fn store(&mut self, frame: &mut Frame, bytes: &[u8]) {
        for &byte in bytes {
            let byte = match frame.mask {
                Some(mask) => byte ^ mask[frame.at % 4],
                None => byte,
            };
            frame.at = frame.at.wrapping_add(1);
            if frame.first & 0x0f >= 8 {
                // A longer one is against the rules, and its end is of no use.
                let _ = self.control.push(byte);
            } else if !self.skip && self.message.push(byte).is_err() {
                self.skip = true;
            }
        }
    }

    /// Ends the frame if all of it has arrived, and says whether that finishes a message.
    fn end(&mut self) -> Option<Kind> {
        let frame = self.frame.filter(|frame| frame.left == 0)?;
        self.frame = None;
        let fin = frame.first & 0x80 != 0;
        match frame.first & 0x0f {
            8 => Some(Kind::Close),
            9 => Some(Kind::Ping),
            10 => Some(Kind::Pong),
            0..8 if fin && !self.skip => Some(Kind::Text),
            0..8 if fin => {
                self.message.clear();
                self.skip = false;
                None
            }
            _ => None,
        }
    }
}

/// Writes one complete message as a client sends it, and returns its length, or `None` if `out`
/// is too small. `mask` should be random.
pub fn frame(kind: Kind, payload: &[u8], mask: [u8; 4], out: &mut [u8]) -> Option<usize> {
    let opcode = match kind {
        Kind::Text => 1,
        Kind::Close => 8,
        Kind::Ping => 9,
        Kind::Pong => 10,
    };
    let mut header = heapless::Vec::<u8, 8>::new();
    let length = u16::try_from(payload.len()).ok()?;
    header.push(0x80 | opcode).ok()?;
    if length < 126 {
        header.push(0x80 | length as u8).ok()?;
    } else {
        header.push(0x80 | 126).ok()?;
        header.extend_from_slice(&length.to_be_bytes()).ok()?;
    }
    header.extend_from_slice(&mask).ok()?;
    let out = out.get_mut(..header.len() + payload.len())?;
    let (start, rest) = out.split_at_mut(header.len());
    start.copy_from_slice(&header);
    for (index, (to, from)) in rest.iter_mut().zip(payload).enumerate() {
        *to = from ^ mask[index % 4];
    }
    Some(out.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{string::String, vec, vec::Vec};

    /// A frame as the server sends it, without a mask.
    fn served(first: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![first];
        match payload.len() {
            length @ 0..126 => bytes.push(length as u8),
            length @ 126..65_536 => {
                bytes.push(126);
                bytes.extend((length as u16).to_be_bytes());
            }
            length => {
                bytes.push(127);
                bytes.extend((length as u64).to_be_bytes());
            }
        }
        bytes.extend(payload);
        bytes
    }

    fn read<const N: usize>(reader: &mut Reader<N>, mut bytes: &[u8]) -> Vec<(Kind, Vec<u8>)> {
        let mut messages = Vec::new();
        while !bytes.is_empty() {
            let (used, message) = reader.push(bytes);
            if let Some((kind, payload)) = message {
                messages.push((kind, payload.to_vec()));
            }
            assert!(used > 0);
            bytes = &bytes[used..];
        }
        messages
    }

    fn text(payload: &str) -> (Kind, Vec<u8>) {
        (Kind::Text, payload.as_bytes().to_vec())
    }

    #[test]
    fn the_request_asks_for_the_websocket() {
        let mut request = String::new();
        let nonce = *b"the sample nonce";
        upgrade_request(&mut request, "printer.local", 7125, None, nonce).unwrap();
        assert_eq!(
            request,
            "GET /websocket HTTP/1.1\r\nHost: printer.local:7125\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        request.clear();
        upgrade_request(&mut request, "a", 80, Some("abc"), nonce).unwrap();
        assert!(request.contains("\r\nX-Api-Key: abc\r\n"));
    }

    #[test]
    fn answers_to_the_upgrade() {
        let yes = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n";
        let mut with_more = yes.to_vec();
        with_more.extend(b"\x81\x00");
        assert_eq!(upgrade_response(&with_more), Ok(Some(yes.len())));
        for end in 0..yes.len() {
            assert_eq!(upgrade_response(&yes[..end]), Ok(None));
        }
        let unauthorized = b"HTTP/1.1 401 Unauthorized\r\n\r\n";
        assert_eq!(upgrade_response(unauthorized), Err(Refusal::Unauthorized));
        for other in [&b"HTTP/1.1 200 OK\r\n\r\n"[..], b"nonsense\r\n\r\n"] {
            assert_eq!(upgrade_response(other), Err(Refusal::Other));
        }
        assert_eq!(upgrade_response(&[b'a'; 4_000]), Err(Refusal::Other));
    }

    #[test]
    fn frames_are_masked() {
        let mask = [1, 2, 3, 4];
        for length in [0, 125, 126, 2_000] {
            let payload: Vec<u8> = (0..length).map(|i| i as u8).collect();
            let mut out = [0; 2_100];
            let size = frame(Kind::Text, &payload, mask, &mut out).unwrap();
            let header = if length < 126 { 6 } else { 8 };
            assert_eq!(size, header + length);
            assert_eq!((out[0], out[1] & 0x80), (0x81, 0x80));
            if length > 0 {
                assert_eq!(
                    out[header + 1 % length],
                    payload[1 % length] ^ mask[1 % length]
                );
            }
            let mut reader = Reader::<2_048>::new();
            assert_eq!(read(&mut reader, &out[..size]), [(Kind::Text, payload)]);
        }
        assert_eq!(frame(Kind::Text, &[0; 10], mask, &mut [0; 15]), None);
        let mut out = [0; 6];
        assert_eq!(frame(Kind::Pong, &[], mask, &mut out), Some(6));
        assert_eq!(out[0], 0x8a);
    }

    #[test]
    fn messages_arrive_byte_by_byte() {
        let mut bytes = served(0x81, b"one");
        bytes.extend(served(0x89, b""));
        bytes.extend(served(0x81, &[b'x'; 200]));
        let mut reader = Reader::<256>::new();
        let mut messages = Vec::new();
        for byte in &bytes {
            messages.extend(read(&mut reader, &[*byte]));
        }
        let long = "x".repeat(200);
        assert_eq!(messages, [text("one"), (Kind::Ping, vec![]), text(&long)]);
    }

    #[test]
    fn fragments_are_joined_and_a_ping_passes_between() {
        let mut bytes = served(0x01, b"he");
        bytes.extend(served(0x89, b"hi"));
        bytes.extend(served(0x00, b"ll"));
        bytes.extend(served(0x80, b"o"));
        bytes.extend(served(0x88, b""));
        let mut reader = Reader::<16>::new();
        assert_eq!(
            read(&mut reader, &bytes),
            [
                (Kind::Ping, b"hi".to_vec()),
                text("hello"),
                (Kind::Close, vec![])
            ]
        );
    }

    #[test]
    fn a_message_too_long_is_skipped_and_the_next_one_arrives() {
        let mut reader = Reader::<16>::new();
        for length in [17, 70_000] {
            let mut bytes = served(0x81, &vec![b'x'; length]);
            bytes.extend(served(0x81, b"next"));
            assert_eq!(read(&mut reader, &bytes), [text("next")]);
        }
        let mut bytes = served(0x01, &[b'x'; 10]);
        bytes.extend(served(0x80, &[b'x'; 10]));
        bytes.extend(served(0x81, b"next"));
        // Binary messages are not used.
        bytes.extend(served(0x82, b"raw"));
        bytes.extend(served(0x81, &[b'y'; 16]));
        assert_eq!(
            read(&mut reader, &bytes),
            [text("next"), text(&"y".repeat(16))]
        );
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut seed = 1_u32;
        for _ in 0..2_000 {
            let bytes: Vec<u8> = (0..64)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            let mut reader = Reader::<32>::new();
            read(&mut reader, &bytes);
            let _ = upgrade_response(&bytes);
        }
    }
}
