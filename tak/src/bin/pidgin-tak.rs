//! `pidgin-tak --adapter <id> --registry <file> --context <file> --partner <code> --scheme <id>
//!  --stale-after <seconds> [--msl-geoid egm96] [--send <host:port> --server-name <name> --ca <pem>
//!  --cert <pem> --key <pem>] (<file-or-dir>... | --listen udp:<host:port>) [--config <file>]`
//!
//! Runs every input through ingest, release toward one partner, and the TAK mapping
//! (`pidgin_adapters::tak`), and writes one JSON line per input to stdout, in sorted path
//! order: `{"input": <name>, "records": [...]}`, every record sent, quarantined, held or
//! refused, with reasons. `--msl-geoid` declares the geoid the feed's MSL altitudes are
//! measured from, so they reach TAK as height above the ellipsoid; without it they reach TAK
//! with hae unknown and the MSL value in `<__pidgin>`. With `--send`, each event also goes to a TAK Server's streaming port
//! over TLS with a client certificate, as real TAK setups require. Stdout is the same with or
//! without `--send`, so two runs hash the same.
//!
//! With `--listen udp:<host:port>` it reads a live feed instead of files, until stopped. Each
//! datagram is cut into source units (a MAVLink datagram into its frames; for any other adapter
//! the datagram is one unit), stamped with the time it arrived, and each unit's line also holds
//! that time (`received_at`) and the unit's bytes (`hex`), so a quarantined unit keeps its
//! source. Units are read in order, so a MAVLink feed's SYSTEM_TIME frames date the positions
//! after them (`pidgin_adapters::mavlink::Clocks`), from files as live. With `--send`, it pings TAK at most once a second while events are unconfirmed and
//! prints `confirmed <n> events` to stderr on each answer.
//!
//! `--config <file>` reads flags from a JSON object, keys without the dashes
//! (`{"adapter": "mavlink", "listen": "udp:0.0.0.0:14550", ...}`). File paths in it are relative
//! to the config file. A flag may not be given twice.
//!
//! Exit codes: 0 when every input was processed (and sent), 2 on usage, I/O or TLS errors.

#[path = "../../../core/pidgin-core/src/bin/common/inputs.rs"]
mod inputs;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::time::{Duration, SystemTime};

use pidgin_adapters::geoid::Geoid;
use pidgin_adapters::tak::{self, Sent, Target};
use pidgin_adapters::{Adapter, Context, by_id};
use pidgin_core::{Egress, Instant, Registry, Tri};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::{Value, json};

const USAGE: &str = "usage: pidgin-tak --adapter <id> --registry <file> --context <file> --partner <code> --scheme <id> --stale-after <seconds> [--msl-geoid egm96] [--send <host:port> --server-name <name> --ca <pem> --cert <pem> --key <pem>] (<file-or-dir>... | --listen udp:<host:port>) [--config <file>]";
const FLAGS: &[&str] = &[
    "--adapter",
    "--registry",
    "--context",
    "--partner",
    "--scheme",
    "--stale-after",
    "--msl-geoid",
    "--send",
    "--server-name",
    "--ca",
    "--cert",
    "--key",
    "--listen",
    "--config",
];
/// Flags that name a file, read relative to the config file that gives them.
const FILE_FLAGS: &[&str] = &["--registry", "--context", "--ca", "--cert", "--key"];

type Server = StreamOwned<ClientConnection, TcpStream>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<(), String> {
    let (flags, paths) = parse(std::env::args().skip(1))?;
    let need = |name: &str| flags.get(name).map(String::as_str).ok_or_else(|| USAGE.to_owned());
    let adapter = by_id(need("--adapter")?).ok_or(USAGE)?;
    let reg = inputs::registry(need("--registry")?)?;
    let ctx_path = need("--context")?;
    let ctx = fs::read(ctx_path)
        .map_err(|e| e.to_string())
        .and_then(|b| Context::from_json(&b))
        .map_err(|e| format!("context {ctx_path}: {e}"))?;
    let egress = Egress::new(need("--partner")?, need("--scheme")?, &reg).map_err(|reasons| {
        reasons
            .iter()
            .map(|r| format!("egress: {} {} {}", r.code.as_str(), r.path, r.detail))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let stale_after_s = need("--stale-after")?.parse().map_err(|_| "--stale-after must be whole seconds")?;
    let msl_geoid = match flags.get("--msl-geoid") {
        Some(name) => Some(Geoid::from_name(name).ok_or("--msl-geoid: the geoid Pidgin knows is egm96")?),
        None => None,
    };
    let target = Target { stale_after_s, msl_geoid };
    let mut server = match flags.get("--send") {
        Some(addr) => Some(connect(addr, need("--server-name")?, need("--ca")?, need("--cert")?, need("--key")?)?),
        None => None,
    };
    let feed = Feed { adapter, reg: &reg, egress: &egress, target };
    match (flags.get("--listen"), paths.is_empty()) {
        (Some(addr), true) => feed.listen(addr, ctx, server),
        (None, false) => {
            let (mut ctx, mut counts) = (ctx, BTreeMap::<&str, usize>::new());
            for (name, bytes) in inputs::read_all(&paths)? {
                ctx.mavlink_clocks.read(&bytes);
                feed.unit(json!({"input": name}), &bytes, &ctx, &mut counts, server.as_mut())?;
            }
            if let Some(server) = server {
                close(server).map_err(|e| format!("send failed: {e}"))?;
            }
            eprintln!("{}: {counts:?}", adapter.id());
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

/// One feed: an adapter, released toward one partner, mapped to CoT.
struct Feed<'a> {
    adapter: &'static dyn Adapter,
    reg: &'a Registry,
    egress: &'a Egress,
    target: Target,
}

impl Feed<'_> {
    /// Every record of one source unit: sent to `server` if there is one, and printed as one
    /// line, `line` with the records added.
    fn unit(
        &self,
        mut line: Value,
        bytes: &[u8],
        ctx: &Context,
        counts: &mut BTreeMap<&'static str, usize>,
        mut server: Option<&mut Server>,
    ) -> Result<(), String> {
        let records = tak::unit(self.adapter, bytes, ctx, self.reg, self.egress, self.target);
        for r in &records {
            let (result, event) = match r {
                Sent::Sent { event, .. } => ("sent", Some(event)),
                Sent::Quarantined { .. } => ("quarantined", None),
                Sent::Held { .. } => ("held", None),
                Sent::Refused { .. } => ("refused", None),
            };
            *counts.entry(result).or_default() += 1;
            if let (Some(server), Some(event)) = (server.as_deref_mut(), event) {
                server.write_all(event.as_bytes()).map_err(|e| format!("send failed: {e}"))?;
            }
        }
        line["records"] = json!(records);
        writeln!(io::stdout().lock(), "{line}").map_err(|e| format!("write failed: {e}"))
    }

    /// Read datagrams from `addr` until stopped, each unit stamped with the time it arrived.
    /// A thread of its own takes datagrams off the socket and stamps them, so waiting on TAK
    /// never stops the feed being read or delays its times.
    fn listen(&self, addr: &str, mut ctx: Context, mut server: Option<Server>) -> Result<(), String> {
        let addr = addr.strip_prefix("udp:").ok_or("--listen takes udp:<host:port>")?;
        let socket = UdpSocket::bind(addr).map_err(|e| format!("listen {addr}: {e}"))?;
        eprintln!("{}: listening on udp:{}", self.adapter.id(), socket.local_addr().map_err(|e| e.to_string())?);
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        let dropped = Arc::new(AtomicU64::new(0));
        std::thread::spawn({
            let dropped = dropped.clone();
            move || read(&socket, &tx, &dropped)
        });
        let mut counts = BTreeMap::new();
        let (mut confirmed, mut last_ping, mut reported) = (0, std::time::Instant::now(), 0);
        loop {
            let lost = dropped.load(Ordering::Relaxed);
            if lost > reported {
                let line = json!({"input": format!("udp:{addr}"), "dropped": lost - reported, "reason": "backlog full: output fell behind the feed"});
                writeln!(io::stdout().lock(), "{line}").map_err(|e| format!("write failed: {e}"))?;
                eprintln!("dropped {} datagrams: output fell behind the feed", lost - reported);
                reported = lost;
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(datagram) => {
                    let (at, peer, bytes) = datagram.map_err(|e| format!("listen {addr}: {e}"))?;
                    ctx.received_at = Tri::Present(at);
                    for unit in units(self.adapter, &bytes) {
                        ctx.mavlink_clocks.read(unit);
                        let line = json!({"input": format!("udp:{peer}"), "received_at": at, "hex": hex(unit)});
                        self.unit(line, unit, &ctx, &mut counts, server.as_mut())?;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(format!("listen {addr}: stopped")),
            }
            let sent = counts.get("sent").copied().unwrap_or(0);
            if let Some(server) = server.as_mut().filter(|_| sent > confirmed && last_ping.elapsed().as_secs() >= 1) {
                confirm(server).map_err(|e| format!("send failed: {e}"))?;
                (confirmed, last_ping) = (sent, std::time::Instant::now());
                eprintln!("confirmed {sent} events");
            }
        }
    }
}

/// Datagrams read but not yet written out. When stdout or TAK falls behind the feed, the
/// backlog stops here, and each datagram past it is dropped and counted, never queued without
/// bound: a Pi has little memory, and a live track is worth more fresh than complete.
const BACKLOG: usize = 1024;

type Datagram = Result<(Instant, SocketAddr, Vec<u8>), String>;

/// Take datagrams off `socket` until it fails or the receiver is gone, each stamped with the
/// time it arrived. One that finds the backlog full is counted in `dropped`.
fn read(socket: &UdpSocket, tx: &SyncSender<Datagram>, dropped: &AtomicU64) {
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
fn units<'a>(adapter: &dyn Adapter, mut datagram: &'a [u8]) -> Vec<&'a [u8]> {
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// TAK's ping. The server answers it with a pong (`t-x-c-t-r`) after the events sent before it,
/// on the same connection, so the pong confirms TAK has taken every event.
const PING: &str = "<event version='2.0' uid='pidgin-tak-ping' type='t-x-c-t' how='m-g' time='1970-01-01T00:00:00Z' start='1970-01-01T00:00:00Z' stale='1970-01-01T00:00:00Z'><point lat='0' lon='0' hae='0' ce='9999999' le='9999999'/><detail/></event>";

/// Ping and wait for the pong. Whatever else TAK sends meanwhile (other clients' events) is
/// read and dropped, so TAK never stalls writing to this client.
fn confirm(server: &mut Server) -> io::Result<()> {
    const PONG: &[u8] = b"t-x-c-t-r";
    server.write_all(PING.as_bytes())?;
    server.flush()?;
    server.sock.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut tail = Vec::new();
    let mut buf = [0u8; 4096];
    while !tail.windows(PONG.len()).any(|w| w == PONG) {
        match server.read(&mut buf)? {
            0 => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "TAK closed before answering the ping")),
            n => {
                tail.drain(..tail.len().saturating_sub(PONG.len() - 1));
                tail.extend_from_slice(&buf[..n]);
            }
        }
    }
    Ok(())
}

/// Confirm, then close. Closing earlier loses events: TAK drops what it has not processed when
/// a connection closes, and nothing else acknowledges an event.
fn close(mut server: Server) -> io::Result<()> {
    confirm(&mut server)?;
    server.conn.send_close_notify();
    server.flush()
}

/// Flags (each takes one value, `--config` adding those of its file) and the remaining paths.
fn parse(args: impl Iterator<Item = String>) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    let (mut flags, mut paths) = (BTreeMap::new(), Vec::new());
    let mut set = |name: String, v: String| match flags.insert(name, v) {
        Some(_) => Err(USAGE.to_owned()),
        None => Ok(()),
    };
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        if a == "--config" {
            let path = args.next().ok_or(USAGE)?;
            for (name, v) in config(Path::new(&path)).map_err(|e| format!("config {path}: {e}"))? {
                set(name, v)?;
            }
        } else if FLAGS.contains(&a.as_str()) {
            let v = args.next().ok_or(USAGE)?;
            set(a, v)?;
        } else if a.starts_with("--") {
            return Err(USAGE.into());
        } else {
            paths.push(a);
        }
    }
    Ok((flags, paths))
}

/// The flags a config file gives, file paths made relative to the file's folder.
fn config(path: &Path) -> Result<Vec<(String, String)>, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let Value::Object(obj) = serde_json::from_slice(&bytes).map_err(|e| e.to_string())? else {
        return Err("must be a JSON object".into());
    };
    let dir = path.parent().unwrap_or(Path::new(""));
    obj.into_iter()
        .map(|(k, v)| {
            let name = format!("--{k}");
            let v = match v {
                Value::String(s) => s,
                Value::Number(n) => n.to_string(),
                _ => return Err(format!("{k:?} must be a string or a number")),
            };
            match name.as_str() {
                "--config" => Err("a config cannot name another config".into()),
                f if FILE_FLAGS.contains(&f) => Ok((name, dir.join(v).to_string_lossy().into_owned())),
                f if FLAGS.contains(&f) => Ok((name, v)),
                _ => Err(format!("{k:?} is not a flag")),
            }
        })
        .collect()
}

/// A TLS stream to the server, trusting only `ca` and presenting `cert` and `key`.
fn connect(addr: &str, server_name: &str, ca: &str, cert: &str, key: &str) -> Result<Server, String> {
    let pem = |path: &str, e: rustls::pki_types::pem::Error| format!("{path}: {e}");
    let mut roots = RootCertStore::empty();
    for c in CertificateDer::pem_file_iter(ca).map_err(|e| pem(ca, e))? {
        roots.add(c.map_err(|e| pem(ca, e))?).map_err(|e| format!("{ca}: {e}"))?;
    }
    let chain = CertificateDer::pem_file_iter(cert)
        .map_err(|e| pem(cert, e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| pem(cert, e))?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| pem(key, e))?;
    // rustls deprecates ring for lacking post-quantum key exchange; its replacement, aws-lc-rs,
    // needs cmake and a C toolchain (rule 24a).
    #[allow(deprecated)] // gate: allow ring is the TLS exception in rule 24a
    let provider = rustls::crypto::ring::default_provider();
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_client_auth_cert(chain, key)
        .map_err(|e| format!("client certificate: {e}"))?;
    let name = ServerName::try_from(server_name.to_owned()).map_err(|e| format!("--server-name: {e}"))?;
    let conn = ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
    let tcp = TcpStream::connect(addr).map_err(|e| format!("connect {addr}: {e}"))?;
    Ok(StreamOwned::new(conn, tcp))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixtures are single frames written by pymavlink's encoder (ci/mavlink/fixtures.py).
    /// Back to back in one datagram, every whole frame comes out as it went in, signed or not,
    /// MAVLink 1 or 2. A truncated frame is left out: its length field claims the next bytes.
    #[test]
    fn a_datagram_of_pymavlink_frames_comes_apart_frame_by_frame() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/adapters/mavlink/in");
        let mut frames: Vec<Vec<u8>> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| !p.ends_with("truncated-frame.bin"))
            .map(|p| fs::read(p).unwrap())
            .collect();
        frames.sort();
        let datagram = frames.concat();
        let mavlink = by_id("mavlink").unwrap();
        assert_eq!(units(mavlink, &datagram), frames.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert_eq!(units(by_id("ais").unwrap(), &datagram), vec![datagram.as_slice()]);
    }

    #[test]
    fn bytes_that_start_no_frame_reach_the_adapter_whole() {
        let mavlink = by_id("mavlink").unwrap();
        assert_eq!(units(mavlink, b"\x00\xfe\x01"), vec![b"\x00\xfe\x01".as_slice()]);
        assert_eq!(units(mavlink, b"\xfd\x40"), vec![b"\xfd\x40".as_slice()]);
    }

    /// The shipped examples name only real flags, and their registry and context exist.
    #[test]
    fn the_example_configs_read() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/mavlink-to-tak");
        for name in ["dry-run.json", "mavlink-to-tak.json"] {
            let flags: BTreeMap<_, _> = config(&dir.join(name)).unwrap().into_iter().collect();
            assert_eq!(flags["--adapter"], "mavlink");
            assert!(Path::new(&flags["--registry"]).is_file() && Path::new(&flags["--context"]).is_file());
        }
    }

    #[test]
    fn config_paths_are_read_from_the_config_folder() {
        let dir = std::env::temp_dir().join("pidgin-tak-config-test");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("feed.json");
        fs::write(&file, r#"{"adapter": "mavlink", "registry": "reg.json", "stale-after": 30}"#).unwrap();
        let (flags, _) = parse(["--config".to_owned(), file.to_string_lossy().into_owned()].into_iter()).unwrap();
        assert_eq!(flags["--registry"], dir.join("reg.json").to_string_lossy());
        assert_eq!(flags["--stale-after"], "30");
        let twice = ["--adapter", "ais", "--config", &file.to_string_lossy()].map(str::to_owned);
        assert!(parse(twice.into_iter()).is_err());
        fs::write(&file, r#"{"listen": "udp:0.0.0.0:14550", "partners": "x"}"#).unwrap();
        assert!(config(&file).unwrap_err().contains("partners"));
    }

    /// A feed faster than the output: nothing reads the backlog, and every datagram past it is
    /// dropped and counted, so memory stays bounded however long the feed runs.
    #[test]
    fn a_full_backlog_drops_and_counts_instead_of_growing() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let to = socket.local_addr().unwrap();
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        let dropped = Arc::new(AtomicU64::new(0));
        std::thread::spawn({
            let dropped = dropped.clone();
            move || read(&socket, &tx, &dropped)
        });
        let feed = UdpSocket::bind("127.0.0.1:0").unwrap();
        for i in 0..BACKLOG + 100 {
            feed.send_to(&(i as u32).to_be_bytes(), to).unwrap();
            if i % 64 == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let start = std::time::Instant::now();
        while dropped.load(Ordering::Relaxed) == 0 && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        let queued: Vec<_> = rx.try_iter().map(|d| d.unwrap().2).collect();
        assert_eq!(queued.len(), BACKLOG);
        assert_eq!(queued[0], 0u32.to_be_bytes(), "the oldest datagrams are kept, in order");
        assert!(dropped.load(Ordering::Relaxed) >= 1);
    }
}
