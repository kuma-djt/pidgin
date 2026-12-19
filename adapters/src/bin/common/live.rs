//! A live feed over UDP for the CLIs: datagrams taken off the socket on a thread of their own,
//! stamped with the time they arrived, and cut into source units.

use std::io::{self, Write};
use std::net::{SocketAddr, UdpSocket};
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

pub type Datagram = Result<(Instant, SocketAddr, Vec<u8>), String>;

/// A bound UDP feed.
pub struct Listener {
    addr: String,
    rx: Receiver<Datagram>,
    dropped: Arc<AtomicU64>,
    reported: u64,
}

impl Listener {
    /// Bind `udp:<host:port>` and start reading. A thread of its own takes datagrams off the
    /// socket and stamps them, so a slow consumer never stops the feed being read or delays
    /// its times.
    pub fn bind(addr: &str, name: &str) -> Result<Listener, String> {
        let addr = addr.strip_prefix("udp:").ok_or("--listen takes udp:<host:port>")?;
        let socket = UdpSocket::bind(addr).map_err(|e| format!("listen {addr}: {e}"))?;
        eprintln!("{name}: listening on udp:{}", socket.local_addr().map_err(|e| e.to_string())?);
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        let dropped = Arc::new(AtomicU64::new(0));
        std::thread::spawn({
            let dropped = dropped.clone();
            move || read(&socket, &tx, &dropped)
        });
        Ok(Listener { addr: addr.to_owned(), rx, dropped, reported: 0 })
    }

    /// The next datagram, or `None` after a second with none. Datagrams dropped since the last
    /// call are reported first, on stdout as `{"input", "dropped": n, "reason"}` and on stderr.
    pub fn next(&mut self) -> Result<Option<(Instant, SocketAddr, Vec<u8>)>, String> {
        let lost = self.dropped.load(Ordering::Relaxed);
        if lost > self.reported {
            let n = lost - self.reported;
            let line = json!({"input": format!("udp:{}", self.addr), "dropped": n, "reason": "backlog full: output fell behind the feed"});
            writeln!(io::stdout().lock(), "{line}").map_err(|e| format!("write failed: {e}"))?;
            eprintln!("dropped {n} datagrams: output fell behind the feed");
            self.reported = lost;
        }
        match self.rx.recv_timeout(Duration::from_secs(1)) {
            Ok(datagram) => datagram.map(Some).map_err(|e| format!("listen {}: {e}", self.addr)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(format!("listen {}: stopped", self.addr)),
        }
    }
}

/// Take datagrams off `socket` until it fails or the receiver is gone, each stamped with the
/// time it arrived. One that finds the backlog full is counted in `dropped`.
pub fn read(socket: &UdpSocket, tx: &SyncSender<Datagram>, dropped: &AtomicU64) {
    let mut buf = vec![0u8; 65_536];
    loop {
        // The transport stamps the time; the adapters never read a clock. To the millisecond:
        // CoT readers such as takproto refuse a time with nine fractional digits, and a host
        // clock is not good to a nanosecond anyway.
        let datagram = socket.recv_from(&mut buf).map_err(|e| e.to_string()).and_then(|(n, peer)| {
            let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e| e.to_string())?;
            let at =
                Instant::new(since.as_secs(), since.subsec_millis() * 1_000_000).ok_or("the clock is out of range")?;
            Ok((at, peer, buf[..n].to_vec()))
        });
        if datagram.is_err() {
            let _ = tx.send(datagram);
            return;
        }
        match tx.try_send(datagram) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => return,
        }
    }
}

/// The source units in one datagram. MAVLink frames are cut by their own length fields
/// (MAVLink 1: `0xFE`, 8 bytes around the payload; MAVLink 2: `0xFD`, 12, plus a 13-byte
/// signature when incompat flag 1 is set); bytes that do not start a frame, and a frame cut
/// short, go to the adapter as one unit, to be quarantined there. Any other adapter reads the
/// whole datagram as one unit.
pub fn units<'a>(adapter: &dyn Adapter, mut datagram: &'a [u8]) -> Vec<&'a [u8]> {
    if adapter.id() != "mavlink" {
        return vec![datagram];
    }
    let mut out = Vec::new();
    while !datagram.is_empty() {
        let len = match datagram {
            [0xFE, len, ..] => 8 + *len as usize,
            [0xFD, len, flags, ..] => 12 + *len as usize + if flags & 1 == 1 { 13 } else { 0 },
            _ => datagram.len(),
        };
        let (unit, rest) = datagram.split_at(len.min(datagram.len()));
        out.push(unit);
        datagram = rest;
    }
    out
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
