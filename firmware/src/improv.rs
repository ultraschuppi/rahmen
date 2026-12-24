//! Setup over the USB cable: the Improv Wi-Fi serial protocol (improv-wifi.com), which the web
//! installer speaks right after flashing. The computer sends the Wi-Fi's name and password; the
//! panel tries them and answers with the address to open next.
//!
//! A packet is `IMPROV`, version 1, a type, a length, the data and a checksum (the sum of all
//! bytes before it). This module frames and parses; `setup.rs` decides what to answer.

const HEADER: &[u8] = b"IMPROV";
const VERSION: u8 = 1;

const TYPE_STATE: u8 = 0x01;
const TYPE_ERROR: u8 = 0x02;
const TYPE_RPC: u8 = 0x03;
const TYPE_RESULT: u8 = 0x04;

pub const STATE_READY: u8 = 0x02;
pub const STATE_PROVISIONING: u8 = 0x03;
pub const STATE_PROVISIONED: u8 = 0x04;

pub const ERROR_NONE: u8 = 0x00;
pub const ERROR_INVALID: u8 = 0x01;
pub const ERROR_UNKNOWN_COMMAND: u8 = 0x02;
pub const ERROR_UNABLE_TO_CONNECT: u8 = 0x03;

pub const CMD_WIFI: u8 = 0x01;
pub const CMD_STATE: u8 = 0x02;
pub const CMD_INFO: u8 = 0x03;
pub const CMD_SCAN: u8 = 0x04;

#[derive(Debug, PartialEq)]
pub enum Command {
    /// Join this Wi-Fi.
    Wifi { ssid: String, password: String },
    State,
    Info,
    Scan,
    Unknown,
    /// A command whose data does not add up.
    Invalid,
}

/// Collects bytes from the serial line and hands out the commands in them. Whatever else is on
/// the line (there should be nothing) is skipped.
#[derive(Default)]
pub struct Reader {
    buf: Vec<u8>,
}

impl Reader {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Command> {
        self.buf.extend_from_slice(bytes);
        let mut found = Vec::new();
        loop {
            let Some(start) = self.buf.windows(HEADER.len()).position(|w| w == HEADER) else {
                // Keep a tail that may be the start of a header.
                let keep = self.buf.len().min(HEADER.len() - 1);
                self.buf.drain(..self.buf.len() - keep);
                break;
            };
            self.buf.drain(..start);
            // header, version, type, length
            if self.buf.len() < HEADER.len() + 3 {
                break;
            }
            let length = self.buf[HEADER.len() + 2] as usize;
            let total = HEADER.len() + 3 + length + 1;
            if self.buf.len() < total {
                break;
            }
            let packet: Vec<u8> = self.buf.drain(..total).collect();
            let sum = packet[..total - 1].iter().fold(0u8, |a, b| a.wrapping_add(*b));
            if packet[HEADER.len()] != VERSION || sum != packet[total - 1] {
                continue;
            }
            if packet[HEADER.len() + 1] == TYPE_RPC {
                found.push(command(&packet[HEADER.len() + 3..total - 1]));
            }
        }
        found
    }
}

/// `data` of an RPC packet: command, length of what follows, then length-prefixed texts.
fn command(data: &[u8]) -> Command {
    let (Some(&cmd), Some(&len)) = (data.first(), data.get(1)) else { return Command::Invalid };
    let rest = &data[2..];
    if rest.len() != len as usize {
        return Command::Invalid;
    }
    match cmd {
        CMD_WIFI => {
            let mut texts = texts(rest);
            match (texts.next(), texts.next()) {
                (Some(Some(ssid)), Some(Some(password))) => Command::Wifi { ssid, password },
                _ => Command::Invalid,
            }
        }
        CMD_STATE => Command::State,
        CMD_INFO => Command::Info,
        CMD_SCAN => Command::Scan,
        _ => Command::Unknown,
    }
}

/// Length-prefixed texts; `None` for one that runs past the end or is not UTF-8.
fn texts(mut rest: &[u8]) -> impl Iterator<Item = Option<String>> + '_ {
    core::iter::from_fn(move || {
        let (&len, tail) = rest.split_first()?;
        if tail.len() < len as usize {
            rest = &[];
            return Some(None);
        }
        let (text, tail) = tail.split_at(len as usize);
        rest = tail;
        Some(String::from_utf8(text.to_vec()).ok())
    })
}

fn packet(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(HEADER.len() + 4 + data.len() + 1);
    p.extend_from_slice(HEADER);
    p.extend_from_slice(&[VERSION, kind, data.len() as u8]);
    p.extend_from_slice(data);
    p.push(p.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
    // Not part of the packet: keeps it apart from a log line on the same wire.
    p.push(b'\n');
    p
}

pub fn state(state: u8) -> Vec<u8> {
    packet(TYPE_STATE, &[state])
}

pub fn error(error: u8) -> Vec<u8> {
    packet(TYPE_ERROR, &[error])
}

/// The answer to `command`: some texts, possibly none. Texts are cut to what fits a packet.
pub fn result(command: u8, texts: &[&str]) -> Vec<u8> {
    let mut data = vec![command, 0];
    for t in texts {
        let bytes = &t.as_bytes()[..t.len().min(120)];
        if data.len() + 1 + bytes.len() > 250 {
            break;
        }
        data.push(bytes.len() as u8);
        data.extend_from_slice(bytes);
    }
    data[1] = (data.len() - 2) as u8;
    packet(TYPE_RESULT, &data)
}
