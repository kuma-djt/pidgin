//! `pidgin-tak (--adapter <id> | --mapping <file>) --registry <file> --context <file> --partner <code> --scheme <id>
//!  --stale-after <seconds> [--msl-geoid egm96] [--detection-dimension air|ground|sea-surface|subsurface|space] [--detection-range <metres>] [--detection-fov <degrees>] [--send <host:port> --server-name <name> --ca <pem>
//!  --cert <pem> --key <pem>] (<file-or-dir>... | --listen (udp:<host:port> | serial:<port>)) [--config <file>]`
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
//! `--mapping <file>` reads a JSON feed by a saved mapping alone, as `pidgin-learn` writes it, in
//! place of an adapter. Its tracks are of what the mapping says the feed tracks. The context's
//! marking must be the mapping's own, so the two cannot disagree unseen.
//!
//! With `--listen udp:<host:port>` it reads a live feed instead of files, until stopped. Each
//! datagram is cut into source units (a MAVLink datagram into its frames; for any other adapter
//! the datagram is one unit), stamped with the time it arrived, and each unit's line also holds
//! that time (`received_at`) and the unit's bytes (`hex`), so a quarantined unit keeps its
//! source. Units are read in order, so a MAVLink feed's SYSTEM_TIME frames date the positions
//! after them (`pidgin_adapters::mavlink::Clocks`), from files as live. `--listen serial:<port>`
//! (`/dev/ttyUSB0`, `COM3`) reads a MeshCore companion radio on that serial port instead: each
//! packet the radio hears is one unit, stamped when it arrived (`--adapter meshcore`). With `--send`, it pings TAK at most once a second while events are unconfirmed and
//! prints `confirmed <n> events` to stderr on each answer.
//!
//! `--config <file>` reads flags from a JSON object, keys without the dashes
//! (`{"adapter": "mavlink", "listen": "udp:0.0.0.0:14550", ...}`). File paths in it are relative
//! to the config file. A flag may not be given twice.
//!
//! Exit codes: 0 when every input was processed (and sent), 2 on usage, I/O or TLS errors.

#[path = "../../../adapters/src/bin/common/flags.rs"]
mod flags;
#[path = "../../../core/pidgin-core/src/bin/common/inputs.rs"]
mod inputs;
#[path = "../../../adapters/src/bin/common/live.rs"]
mod live;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use pidgin_adapters::bits::hex;
use pidgin_adapters::geoid::Geoid;
use pidgin_adapters::mapped::Mapped;
use pidgin_adapters::tak::{self, Dimension, Sent, Target};
use pidgin_adapters::{Adapter, Context, by_id};
use pidgin_core::{Egress, Registry, Tri};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::{Value, json};

use flags::Flags;
use live::{Listener, units};

const USAGE: &str = "usage: pidgin-tak (--adapter <id> | --mapping <file>) --registry <file> --context <file> --partner <code> --scheme <id> --stale-after <seconds> [--msl-geoid egm96] [--detection-dimension air|ground|sea-surface|subsurface|space] [--detection-range <metres>] [--detection-fov <degrees>] [--send <host:port> --server-name <name> --ca <pem> --cert <pem> --key <pem>] (<file-or-dir>... | --listen (udp:<host:port> | serial:<port>)) [--config <file>]";
const FLAGS: Flags =
    Flags { usage: USAGE, names: NAMES, files: &["--mapping", "--registry", "--context", "--ca", "--cert", "--key"] };
const NAMES: &[&str] = &[
    "--adapter",
    "--mapping",
    "--registry",
    "--context",
    "--partner",
    "--scheme",
    "--stale-after",
    "--msl-geoid",
    "--detection-dimension",
    "--detection-range",
    "--detection-fov",
    "--send",
    "--server-name",
    "--ca",
    "--cert",
    "--key",
    "--listen",
    "--config",
];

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
    let (flags, paths) = FLAGS.parse(std::env::args().skip(1))?;
    let need = |name: &str| flags.get(name).map(String::as_str).ok_or_else(|| USAGE.to_owned());
    let reg = inputs::registry(need("--registry")?)?;
    let ctx_path = need("--context")?;
    let ctx = fs::read(ctx_path)
        .map_err(|e| e.to_string())
        .and_then(|b| Context::from_json(&b))
        .map_err(|e| format!("context {ctx_path}: {e}"))?;
    let mapping = match flags.get("--mapping") {
        Some(path) => Some(mapping(path, &reg, &ctx)?),
        None => None,
    };
    let adapter: &dyn Adapter = match (flags.get("--adapter"), &mapping) {
        (Some(id), None) => by_id(id).ok_or(USAGE)?,
        (None, Some(m)) => m,
        _ => return Err(USAGE.into()),
    };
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
    let detection_dimension = match flags.get("--detection-dimension") {
        Some(name) => {
            Some(Dimension::parse(name).ok_or(format!("--detection-dimension: one of {}", Dimension::NAMES))?)
        }
        None => None,
    };
    let detection_range_m = match flags.get("--detection-range") {
        Some(m) => Some(m.parse().map_err(|_| "--detection-range must be whole metres")?),
        None => None,
    };
    let detection_fov_deg = match flags.get("--detection-fov") {
        Some(d) => Some(
            d.parse()
                .ok()
                .filter(|d| (1..=360).contains(d))
                .ok_or("--detection-fov must be whole degrees, 1 to 360")?,
        ),
        None => None,
    };
    let target = Target {
        stale_after_s,
        msl_geoid,
        track_dimension: mapping.as_ref().and_then(Mapped::dimension),
        detection_dimension,
        detection_range_m,
        detection_fov_deg,
    };
    let mut server = match flags.get("--send") {
        Some(addr) => Some(connect(addr, need("--server-name")?, need("--ca")?, need("--cert")?, need("--key")?)?),
        None => None,
    };
    let feed = Feed { adapter, reg: &reg, egress: &egress, target };
    match (flags.get("--listen"), paths.is_empty()) {
        (Some(addr), true) => feed.listen(addr, ctx, server),
        (None, false) => {
            let (mut ctx, mut counts) = (ctx, BTreeMap::<&str, usize>::new());
            for (name, bytes) in inputs::read_each(&paths)?.collect::<Result<Vec<_>, _>>()? {
                ctx.read(&bytes);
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

/// A saved mapping, whose marking is the one the context gives.
fn mapping(path: &str, reg: &Registry, ctx: &Context) -> Result<Mapped, String> {
    let bytes = fs::read(path).map_err(|e| format!("mapping {path}: {e}"))?;
    let mapping = Mapped::from_json(&bytes, reg).map_err(|reasons| {
        let lines = reasons.iter().map(|r| format!("mapping {path}: {} {} {}", r.code.as_str(), r.path, r.detail));
        lines.collect::<Vec<_>>().join("\n")
    })?;
    if mapping.declaration().default_marking != ctx.marking {
        return Err(format!(
            "mapping {path}: its marking is not the context's; make the mapping again with this context"
        ));
    }
    Ok(mapping)
}

/// One feed: an adapter, released toward one partner, mapped to CoT.
struct Feed<'a> {
    adapter: &'a dyn Adapter,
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
    fn listen(&self, addr: &str, mut ctx: Context, mut server: Option<Server>) -> Result<(), String> {
        let mut feed = Listener::bind(addr, self.adapter.id())?;
        let mut counts = BTreeMap::new();
        let (mut confirmed, mut last_ping) = (0, std::time::Instant::now());
        loop {
            if let Some((at, from, bytes)) = feed.next()? {
                ctx.received_at = Tri::Present(at);
                for unit in units(self.adapter, &bytes) {
                    ctx.read(unit);
                    let line = json!({"input": from, "received_at": at, "hex": hex(unit)});
                    self.unit(line, unit, &ctx, &mut counts, server.as_mut())?;
                }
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
    use std::net::UdpSocket;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;

    use live::{BACKLOG, Sentences, companion, read};
    use pidgin_core::Instant;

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

    /// Message 5 comes in two sentences, one datagram each from most receivers. Whatever comes
    /// between them, it goes to the adapter whole, and no line is lost.
    #[test]
    fn ais_sentences_in_separate_datagrams_make_one_message() {
        let ais = |name: &str| {
            fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/adapters/ais/in").join(name)).unwrap()
        };
        let (named, other) = (ais("type5-static-two-fragments.nmea"), ais("type1-under-way.nmea"));
        let half = named.iter().position(|b| *b == b'\n').unwrap() + 1;
        let (first, last) = named.split_at(half);
        let at = |s| Instant::new(s, 0).unwrap();
        let mut sentences = Sentences::default();
        let mut join = |s, from: &str, bytes: &[u8]| sentences.join((at(s), from.to_owned(), bytes.to_vec()));
        let one = |s, from: &str, bytes: &[u8]| (at(s), from.to_owned(), bytes.to_vec());

        assert_eq!(join(1, "a", first), vec![]);
        assert_eq!(join(1, "b", last), vec![one(1, "b", last)], "another sender's sentence is not the rest of it");
        assert_eq!(join(2, "a", &other), vec![one(2, "a", &other)]);
        assert_eq!(join(3, "a", last), vec![one(3, "a", &named)]);
        // Several messages in one datagram come apart; a line end the sender left out is put in.
        assert_eq!(join(4, "a", &[&other[..], &named].concat()), vec![one(4, "a", &other), one(4, "a", &named)]);
        assert_eq!(join(5, "a", first.strip_suffix(b"\n").unwrap()), vec![]);
        assert_eq!(join(5, "a", last), vec![one(5, "a", &named)]);
        // A first sentence whose second never comes goes on as it is: when the next message takes
        // its place, or in time.
        assert_eq!(join(6, "a", first), vec![]);
        assert_eq!(join(7, "a", first), vec![one(6, "a", first)]);
        assert_eq!(sentences.give_up(at(12)), vec![]);
        assert_eq!(sentences.give_up(at(13)), vec![one(7, "a", first)]);
        assert_eq!(sentences.give_up(at(99)), vec![]);
        // On a busy feed the next datagram's arrival tells the time, not the clock.
        let mut join = |s, bytes: &[u8]| sentences.join((at(s), "a".to_owned(), bytes.to_vec()));
        assert_eq!(join(20, first), vec![]);
        assert_eq!(join(26, last), vec![one(20, "a", first), one(26, "a", last)]);
    }

    /// A sender cannot make the feed hold more than it should: what AIS does not allow is passed
    /// on at once, and past the most messages held the oldest is.
    #[test]
    fn ais_sentences_held_are_bounded() {
        let at = Instant::new(1, 0).unwrap();
        let mut sentences = Sentences::default();
        let mut join = |bytes: &str| sentences.join((at, "a".to_owned(), bytes.into()));
        for refused in ["!AIVDM,10,1,1,A,0,0*00\n".to_owned(), format!("!AIVDM,2,1,1,A,{},0*00\n", "0".repeat(300))] {
            assert_eq!(join(&refused), vec![(at, "a".to_owned(), refused.clone().into())]);
        }
        let first = |id: usize| format!("!AIVDM,2,1,{id},A,0,0*00\n");
        for id in 0..1024 {
            assert_eq!(join(&first(id)), vec![]);
        }
        assert_eq!(join(&first(1024)), vec![(at, "a".to_owned(), first(0).into())]);
    }

    #[test]
    fn bytes_that_start_no_frame_reach_the_adapter_whole() {
        let mavlink = by_id("mavlink").unwrap();
        assert_eq!(units(mavlink, b"\x00\xfe\x01"), vec![b"\x00\xfe\x01".as_slice()]);
        assert_eq!(units(mavlink, b"\xfd\x40"), vec![b"\xfd\x40".as_slice()]);
    }

    /// The fixtures are single data blocks written by libasterix (ci/cat048/fixtures.py), one of
    /// them CAT034: a radar sends its north markers and target reports in the same datagram.
    #[test]
    fn a_datagram_of_asterix_data_blocks_comes_apart_block_by_block() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/adapters/cat048/in");
        let blocks: Vec<Vec<u8>> = fs::read_dir(dir).unwrap().map(|e| fs::read(e.unwrap().path()).unwrap()).collect();
        let datagram = blocks.concat();
        let whole: Vec<&[u8]> = blocks.iter().map(Vec::as_slice).collect();
        for id in ["cat048", "cat062"] {
            assert_eq!(units(by_id(id).unwrap(), &datagram), whole);
        }
        // A length shorter than its own header, and a block cut short, reach the adapter whole.
        let cat048 = by_id("cat048").unwrap();
        for bad in [&b"\x30\x00\x02\x30\x00\x03"[..], b"\x30\x00\x09\xf0", b"\x30"] {
            assert_eq!(units(cat048, bad), vec![bad]);
        }
    }

    /// A frame as MeshCore's ArduinoSerialInterface::writeFrame writes it: `>`, the length
    /// little-endian, the frame.
    fn frame(body: &[u8]) -> Vec<u8> {
        [&b">"[..], &(body.len() as u16).to_le_bytes(), body].concat()
    }

    /// A companion radio's stream: boot text, a `PUSH_CODE_ADVERT` (0x80, the key alone), a
    /// stray `>` with no length a frame can have, then the over-the-air advertisement in a
    /// `PUSH_CODE_LOG_RX_DATA` frame (MyMesh::logRxRaw: 0x88, SNR times 4, RSSI, the packet).
    /// However the bytes come off the port, one at a time or all at once, the packet comes out
    /// once, whole, and every other byte is counted.
    #[test]
    fn a_companion_stream_gives_each_heard_packet_whatever_the_reads() {
        let file =
            concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures/public/meshcore/meshcore-decoder-readme-advert.bin");
        let packet = fs::read(file).unwrap();
        let heard = frame(&[&[0x88, 0x28, 0xA6][..], &packet].concat());
        let other = [&b"boot ok\r\n"[..], &frame(&[0x80; 33]), b">\x00\x00", b">\xff\x01"].concat();
        let stream = [&other[..], &heard, b">\x10"].concat();
        for chunk in [1, 7, stream.len()] {
            let (mut buf, mut packets, mut skipped) = (Vec::new(), Vec::new(), 0);
            for piece in stream.chunks(chunk) {
                buf.extend_from_slice(piece);
                let (p, n) = companion(&mut buf);
                packets.extend(p);
                skipped += n;
            }
            assert_eq!(packets, vec![packet.clone()], "reads of {chunk}");
            assert_eq!(skipped, other.len() as u64, "reads of {chunk}");
            assert_eq!(buf, b">\x10", "a frame not yet whole waits for the next read");
        }
    }

    /// The shipped examples name only real flags, and their registry and context exist.
    #[test]
    fn the_example_configs_read() {
        for (adapter, example) in [("mavlink", "mavlink-to-tak"), ("meshcore", "meshcore-to-tak")] {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples").join(example);
            for name in ["dry-run.json".to_owned(), format!("{example}.json")] {
                let flags: BTreeMap<_, _> = FLAGS.config(&dir.join(name)).unwrap().into_iter().collect();
                assert_eq!(flags["--adapter"], adapter);
                assert!(Path::new(&flags["--registry"]).is_file() && Path::new(&flags["--context"]).is_file());
            }
        }
    }

    #[test]
    fn config_paths_are_read_from_the_config_folder() {
        let dir = std::env::temp_dir().join("pidgin-tak-config-test");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("feed.json");
        fs::write(&file, r#"{"adapter": "mavlink", "registry": "reg.json", "stale-after": 30}"#).unwrap();
        let (flags, _) = FLAGS.parse(["--config".to_owned(), file.to_string_lossy().into_owned()].into_iter()).unwrap();
        assert_eq!(flags["--registry"], dir.join("reg.json").to_string_lossy());
        assert_eq!(flags["--stale-after"], "30");
        let twice = ["--adapter", "ais", "--config", &file.to_string_lossy()].map(str::to_owned);
        assert!(FLAGS.parse(twice.into_iter()).is_err());
        fs::write(&file, r#"{"listen": "udp:0.0.0.0:14550", "partners": "x"}"#).unwrap();
        assert!(FLAGS.config(&file).unwrap_err().contains("partners"));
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
