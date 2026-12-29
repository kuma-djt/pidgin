//! A live feed for the CLIs, over UDP or from a MeshCore companion radio on a serial port: units
//! taken off the feed on a thread of their own, stamped with the time they arrived, and (for
//! UDP) cut into source units, or for AIS put together from its sentences.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::UdpSocket;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::{Duration, SystemTime};

use pidgin_adapters::Adapter;
use pidgin_core::Instant;
use serde_json::json;

/// Datagrams read but not yet handled. When output falls behind the feed, the backlog stops
/// here, and each datagram past it is dropped and counted, never queued without bound: a Pi
/// has little memory, and a live track is worth more fresh than complete.
pub const BACKLOG: usize = 1024;

/// A datagram (or a packet off a serial port): when it arrived, where from, its bytes.
pub type Datagram = Result<Arrived, String>;
type Arrived = (Instant, String, Vec<u8>);

/// A bound feed.
pub struct Listener {
    addr: String,
    rx: Receiver<Datagram>,
    dropped: Arc<AtomicU64>,
    skipped: Arc<AtomicU64>,
    reported: [u64; 2],
    /// AIS only: sentences waiting for the rest of their message.
    sentences: Option<Sentences>,
    ready: VecDeque<Arrived>,
}

impl Listener {
    /// Bind `udp:<host:port>`, or open `serial:<port>`, and start reading. A thread of its own
    /// takes units off the feed and stamps them, so a slow consumer never stops the feed being
    /// read or delays its times.
    ///
    /// A serial port is a MeshCore companion radio, so the adapter must be `meshcore`. The port
    /// is set to 115200 baud, 8N1, raw (no echo, no line editing) with the system's own tool
    /// (`stty`, or `mode` on Windows), and is only ever read: Pidgin sends the radio nothing.
    pub fn bind(addr: &str, adapter: &str) -> Result<Listener, String> {
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        let dropped = Arc::new(AtomicU64::new(0));
        let skipped = Arc::new(AtomicU64::new(0));
        let label = if let Some(host) = addr.strip_prefix("udp:") {
            let socket = UdpSocket::bind(host).map_err(|e| format!("listen {host}: {e}"))?;
            let label = format!("udp:{}", socket.local_addr().map_err(|e| e.to_string())?);
            let dropped = dropped.clone();
            std::thread::spawn(move || read(&socket, &tx, &dropped));
            label
        } else if let Some(port) = addr.strip_prefix("serial:") {
            if adapter != "meshcore" {
                return Err("--listen serial: reads a MeshCore companion radio; give --adapter meshcore".into());
            }
            let file = open_serial(port)?;
            let (dropped, skipped, from) = (dropped.clone(), skipped.clone(), addr.to_owned());
            std::thread::spawn(move || read_serial(file, &from, &tx, &dropped, &skipped));
            addr.to_owned()
        } else {
            return Err("--listen takes udp:<host:port> or serial:<port>".into());
        };
        eprintln!("{adapter}: listening on {label}");
        let sentences = (adapter == "ais").then(Sentences::default);
        Ok(Listener { addr: label, rx, dropped, skipped, reported: [0, 0], sentences, ready: VecDeque::new() })
    }

    /// The next datagram, or `None` after a second with none. An AIS feed gives messages
    /// ([`Sentences`]), and `None` too while one is still in pieces. Datagrams dropped since the last
    /// call are reported first, on stdout as `{"input", "dropped": n, "reason"}` and on stderr,
    /// and so are serial bytes that were no received packet, as `{"input", "skipped_bytes": n,
    /// "reason"}`.
    pub fn next(&mut self) -> Result<Option<Arrived>, String> {
        let counters = [
            (&self.dropped, "dropped", "backlog full: output fell behind the feed"),
            (&self.skipped, "skipped_bytes", "not a heard packet: the radio's own frames, or noise"),
        ];
        for ((count, key, reason), reported) in counters.into_iter().zip(&mut self.reported) {
            let now = count.load(Ordering::Relaxed);
            if now > *reported {
                let n = now - *reported;
                let line = json!({"input": self.addr, key: n, "reason": reason});
                writeln!(io::stdout().lock(), "{line}").map_err(|e| format!("write failed: {e}"))?;
                eprintln!("{key} {n}: {reason}");
                *reported = now;
            }
        }
        if let Some(message) = self.ready.pop_front() {
            return Ok(Some(message));
        }
        match self.rx.recv_timeout(Duration::from_secs(1)) {
            Ok(datagram) => {
                let datagram = datagram.map_err(|e| format!("listen {}: {e}", self.addr))?;
                let Some(sentences) = &mut self.sentences else { return Ok(Some(datagram)) };
                self.ready.extend(sentences.join(datagram));
                Ok(self.ready.pop_front())
            }
            // Only now is every sentence that has arrived read, so one still missing is late.
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(sentences) = &mut self.sentences {
                    self.ready.extend(sentences.give_up(now()?));
                }
                Ok(self.ready.pop_front())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(format!("listen {}: stopped", self.addr)),
        }
    }
}

/// AIS messages out of NMEA datagrams. Receivers send each `!AIVDM` sentence as it comes, so a
/// message in several sentences (a ship's name, in message 5) arrives in several datagrams, with
/// another message's sentence between them now and then, and some senders put several messages in
/// one datagram. The sentences of one message share a sender, talker, sentence count, message ID
/// and channel, and come in order.
///
/// Nothing is dropped: a line that belongs to no message, and a message whose next sentence did
/// not come, go to the adapter as they are, to be quarantined there.
#[derive(Default)]
pub struct Sentences(Vec<Part>);

/// A message with its first sentences: what the rest must match, and how many have come.
struct Part {
    key: [String; 4],
    count: usize,
    arrived: Arrived,
}

impl Sentences {
    /// Seconds a message waits for its next sentence. A receiver hears a whole message within a
    /// tenth of a second.
    const WAIT_S: u64 = 5;
    /// What a sender can make a small node hold: this many messages, of sentences this long. AIS
    /// has at most 9 sentences to a message, of 82 characters each.
    const MOST: usize = 1024;
    const LONGEST: usize = 256;

    /// The messages `datagram` completes, stamped with the time their last sentence arrived, and
    /// those whose next sentence had not come by the time it arrived.
    pub fn join(&mut self, (at, from, datagram): Arrived) -> Vec<Arrived> {
        let mut out = self.give_up(at);
        for line in datagram.split_inclusive(|b| *b == b'\n') {
            let alone = (at, from.clone(), line.to_vec());
            let text = String::from_utf8_lossy(line);
            let fields: Vec<&str> = text.split(',').collect();
            let (talker, total, number, id, channel) = match fields[..] {
                [talker, total, number, id, channel, ..] if talker.starts_with('!') => {
                    (talker, total.parse().unwrap_or(1), number.parse().unwrap_or(0), id, channel)
                }
                _ => ("", 1, 0, "", ""),
            };
            if !(2..=9).contains(&total) || line.len() > Self::LONGEST {
                out.push(alone);
                continue;
            }
            let key = [&from, &format!("{talker},{total}"), id, channel].map(str::to_owned);
            let started = self.0.iter().position(|p| p.key == key).map(|i| self.0.remove(i));
            match started {
                Some(mut part) if number == part.count + 1 => {
                    // The sentences of one message are lines; a sender may end a datagram without one.
                    if !part.arrived.2.ends_with(b"\n") {
                        part.arrived.2.push(b'\n');
                    }
                    part.arrived.0 = at;
                    part.arrived.2.extend_from_slice(line);
                    part.count += 1;
                    if number == total {
                        out.push(part.arrived);
                    } else {
                        self.0.push(part);
                    }
                }
                started => {
                    out.extend(started.map(|p| p.arrived));
                    if number == 1 {
                        if self.0.len() == Self::MOST {
                            out.push(self.0.remove(0).arrived);
                        }
                        self.0.push(Part { key, count: 1, arrived: alone });
                    } else {
                        out.push(alone);
                    }
                }
            }
        }
        out
    }

    /// The messages whose next sentence has not come in time.
    pub fn give_up(&mut self, now: Instant) -> Vec<Arrived> {
        let (late, waiting) =
            std::mem::take(&mut self.0).into_iter().partition(|p| p.arrived.0.s + Self::WAIT_S < now.s);
        self.0 = waiting;
        Vec::into_iter(late).map(|p: Part| p.arrived).collect()
    }
}

/// The time now. The transport stamps the time; the adapters never read a clock. To the
/// millisecond: CoT readers such as takproto refuse a time with nine fractional digits, and a
/// host clock is not good to a nanosecond anyway.
fn now() -> Result<Instant, String> {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e| e.to_string())?;
    Instant::new(since.as_secs(), since.subsec_millis() * 1_000_000).ok_or_else(|| "the clock is out of range".into())
}

/// Queue one datagram, or count it in `dropped` when the backlog is full. False once nothing
/// reads the queue, or after an error, which ends the feed.
fn queue(tx: &SyncSender<Datagram>, datagram: Datagram, dropped: &AtomicU64) -> bool {
    if datagram.is_err() {
        let _ = tx.send(datagram);
        return false;
    }
    match tx.try_send(datagram) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) => {
            dropped.fetch_add(1, Ordering::Relaxed);
            true
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

/// Take datagrams off `socket` until it fails or the receiver is gone, each stamped with the
/// time it arrived. One that finds the backlog full is counted in `dropped`.
pub fn read(socket: &UdpSocket, tx: &SyncSender<Datagram>, dropped: &AtomicU64) {
    let mut buf = vec![0u8; 65_536];
    loop {
        let datagram = socket
            .recv_from(&mut buf)
            .map_err(|e| e.to_string())
            .and_then(|(n, peer)| Ok((now()?, format!("udp:{peer}"), buf[..n].to_vec())));
        if !queue(tx, datagram, dropped) {
            return;
        }
    }
}

/// Bytes asked of the port per read. Windows' ReadFile on a COM port set by `mode` waits for
/// the whole buffer, so it reads a byte at a time; a raw tty returns whatever has arrived.
const CHUNK: usize = if cfg!(windows) { 1 } else { 4096 };

/// Read a MeshCore companion radio's serial stream until the port fails or closes, each
/// received packet stamped with the time its frame was whole.
fn read_serial(mut port: File, from: &str, tx: &SyncSender<Datagram>, dropped: &AtomicU64, skipped: &AtomicU64) {
    let (mut chunk, mut stream) = ([0u8; CHUNK], Vec::new());
    loop {
        let read = match port.read(&mut chunk) {
            Ok(0) => Err("the port closed".to_owned()),
            r => r.map_err(|e| e.to_string()),
        };
        match read {
            Ok(n) => stream.extend_from_slice(&chunk[..n]),
            Err(e) => {
                queue(tx, Err(e), dropped);
                return;
            }
        }
        let (packets, n) = companion(&mut stream);
        skipped.fetch_add(n, Ordering::Relaxed);
        for packet in packets {
            if !queue(tx, now().map(|at| (at, from.to_owned(), packet)), dropped) {
                return;
            }
        }
    }
}

/// `MAX_FRAME_SIZE` in MeshCore's BaseSerialInterface.h.
const MAX_FRAME: usize = 176;
/// `PUSH_CODE_LOG_RX_DATA` in MeshCore's companion_radio/MyMesh.cpp.
const LOG_RX_DATA: u8 = 0x88;

/// Take every whole frame off the front of a MeshCore companion radio's USB serial stream.
/// Returns the packet each received-packet frame holds, in order, and how many bytes were none:
/// the radio's other frames, and anything outside a frame. A frame not yet whole stays in
/// `stream` for the next read.
///
/// The radio writes each frame as `>`, its length as two bytes little-endian (1 to 176), then
/// the frame (ArduinoSerialInterface::writeFrame). For every packet its radio hears it writes,
/// unasked, a frame holding `PUSH_CODE_LOG_RX_DATA` (0x88), the SNR times 4, the RSSI, then
/// the packet's bytes as they came over the air (MyMesh::logRxRaw). A `>` with a length of 0 or
/// over 176 starts no frame; it and any other byte outside a frame are skipped one at a time.
pub fn companion(stream: &mut Vec<u8>) -> (Vec<Vec<u8>>, u64) {
    let (mut packets, mut skipped, mut at) = (Vec::new(), 0, 0);
    loop {
        match &stream[at..] {
            [b'>', lo, hi, body @ ..] => {
                let len = usize::from(u16::from_le_bytes([*lo, *hi]));
                if len == 0 || len > MAX_FRAME {
                    (skipped, at) = (skipped + 1, at + 1);
                    continue;
                }
                let Some(frame) = body.get(..len) else { break };
                match frame {
                    [LOG_RX_DATA, _snr, _rssi, packet @ ..] => packets.push(packet.to_vec()),
                    _ => skipped += 3 + len as u64,
                }
                at += 3 + len;
            }
            [b'>', ..] | [] => break,
            _ => (skipped, at) = (skipped + 1, at + 1),
        }
    }
    stream.drain(..at);
    (packets, skipped)
}

/// Open a serial port to read, set to 115200 8N1 raw. `stty` sets the port it gets as standard
/// input, here the handle Pidgin holds, because macOS resets a port's settings when the last
/// handle to it closes.
#[cfg(not(windows))]
fn open_serial(port: &str) -> Result<File, String> {
    let file = File::open(port).map_err(|e| format!("serial {port}: {e}"))?;
    let tty = file.try_clone().map_err(|e| format!("serial {port}: {e}"))?;
    let out = Command::new("stty")
        .args(["115200", "raw", "cs8", "-parenb", "-cstopb", "clocal", "-echo"])
        .stdin(tty)
        .output()
        .map_err(|e| format!("serial {port}: stty: {e}"))?;
    if !out.status.success() {
        return Err(format!("serial {port}: stty: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(file)
}

/// Open a serial port (`COM3`, or `\\.\COM3`) to read, set to 115200 8N1 by `mode` first: a COM
/// port takes one handle at a time.
#[cfg(windows)]
fn open_serial(port: &str) -> Result<File, String> {
    let name = port.trim_start_matches(r"\\.\");
    let out = Command::new("mode.com")
        .args([&format!("{name}:"), "BAUD=115200", "PARITY=N", "DATA=8", "STOP=1", "TO=OFF", "DTR=ON", "RTS=ON"])
        .output()
        .map_err(|e| format!("serial {port}: mode: {e}"))?;
    if !out.status.success() {
        return Err(format!("serial {port}: mode: {}", String::from_utf8_lossy(&out.stdout).trim()));
    }
    // CreateFile on a communications resource takes share mode 0: exclusive access.
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(format!(r"\\.\{name}"))
        .map_err(|e| format!("serial {port}: {e}"))
}

/// The source units in one datagram, cut by their own length fields: MAVLink frames (MAVLink 1:
/// `0xFE`, 8 bytes around the payload; MAVLink 2: `0xFD`, 12, plus a 13-byte signature when
/// incompat flag 1 is set) and ASTERIX data blocks (a category octet, then a 2-octet length that
/// counts all 3; a radar puts blocks of several categories in one datagram). Bytes that do not
/// start a unit, and a unit cut short, go to the adapter as one unit, to be quarantined there.
/// Any other adapter reads the whole datagram as one unit.
pub fn units<'a>(adapter: &dyn Adapter, mut datagram: &'a [u8]) -> Vec<&'a [u8]> {
    if !matches!(adapter.id(), "mavlink" | "cat048" | "cat062") {
        return vec![datagram];
    }
    let mut out = Vec::new();
    while !datagram.is_empty() {
        let len = match (adapter.id(), datagram) {
            ("mavlink", [0xFE, len, ..]) => 8 + *len as usize,
            ("mavlink", [0xFD, len, flags, ..]) => 12 + *len as usize + if flags & 1 == 1 { 13 } else { 0 },
            ("mavlink", _) => datagram.len(),
            (_, [_, hi, lo, ..]) if u16::from_be_bytes([*hi, *lo]) >= 3 => u16::from_be_bytes([*hi, *lo]) as usize,
            _ => datagram.len(),
        };
        let (unit, rest) = datagram.split_at(len.min(datagram.len()));
        out.push(unit);
        datagram = rest;
    }
    out
}
