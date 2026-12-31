//! `pidgin-filter --adapter <id> --registry <file> --context <file> [--forward udp:<host:port>]
//!  (<file-or-dir>... | --listen (udp:<host:port> | serial:<port>)) [--config <file>]`
//!
//! Malformed? No passage. Checks every source unit the way Pidgin's ingest does (the adapter's
//! decode, then the core's boundary validation) and lets a unit through only when every record
//! in it passes. A MAVLink frame of a message Pidgin does not map (a heartbeat, a command) passes
//! on its framing and checksum alone; one whose message ID is not in the MAVLink set this build
//! knows is blocked, since its checksum cannot be checked. A unit that passes goes on unchanged, byte for byte: nothing is translated.
//! With `--forward`, passed units go out as UDP datagrams to that address: live, the passed
//! units of each datagram leave together in one datagram, in order; from files, one datagram
//! per file. Live, each datagram is cut into units as `pidgin-tak --listen` cuts it (a MAVLink
//! datagram into its frames); `--listen serial:<port>` reads a MeshCore companion radio, one
//! unit per packet it hears, as in `pidgin-tak`.
//!
//! Stdout has one line per blocked unit, `{"input", "reasons": [...]}` (live, also
//! `received_at` and the unit's bytes as `hex`), and a totals line,
//! `{"totals": {"passed": n, "blocked": n, "by_reason": {"<code> <path>": n}}}`. `by_reason`
//! counts blocked units under each reason they had, once each, array indexes in paths written
//! `*`. From
//! files, the totals come once, last, and the output depends only on the inputs. Live, they come
//! at most once a second, when they changed. A datagram dropped because the filter fell behind
//! the feed is counted on a line of its own (`{"dropped": n}`), as in `pidgin-tak --listen`.
//!
//! `--config <file>` reads flags from a JSON object, keys without the dashes. File paths in it
//! are relative to the config file.
//!
//! Exit codes: 0 when every input was processed, 2 on usage or I/O errors.

#[path = "common/flags.rs"]
mod flags;
#[path = "../../../core/pidgin-core/src/bin/common/inputs.rs"]
mod inputs;
#[path = "common/live.rs"]
mod live;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::process::ExitCode;

use pidgin_adapters::bits::hex;
use pidgin_adapters::{Adapter, Context, by_id, mavlink, run};
use pidgin_core::{Reason, Registry, Tri};
use serde_json::{Value, json};

use flags::Flags;
use live::{Listener, units};

const USAGE: &str = "usage: pidgin-filter --adapter <id> --registry <file> --context <file> [--forward udp:<host:port>] (<file-or-dir>... | --listen (udp:<host:port> | serial:<port>)) [--config <file>]";
const FLAGS: Flags = Flags {
    usage: USAGE,
    names: &["--adapter", "--registry", "--context", "--forward", "--listen", "--config"],
    files: &["--registry", "--context"],
};

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn start() -> Result<(), String> {
    let (flags, paths) = FLAGS.parse(std::env::args().skip(1))?;
    let need = |name: &str| flags.get(name).map(String::as_str).ok_or_else(|| USAGE.to_owned());
    let adapter = by_id(need("--adapter")?).ok_or(USAGE)?;
    let reg = inputs::registry(need("--registry")?)?;
    let ctx_path = need("--context")?;
    let ctx = fs::read(ctx_path)
        .map_err(|e| e.to_string())
        .and_then(|b| Context::from_json(&b))
        .map_err(|e| format!("context {ctx_path}: {e}"))?;
    let forward = flags.get("--forward").map(|a| Forward::to(a)).transpose()?;
    let mut filter = Filter { adapter, reg: &reg, forward, totals: Totals::default() };
    match (flags.get("--listen"), paths.is_empty()) {
        (Some(addr), true) => filter.listen(addr, &ctx),
        (None, false) => {
            for (name, bytes) in inputs::read_each(&paths)?.collect::<Result<Vec<_>, _>>()? {
                filter.datagram(json!({"input": name}), &[&bytes], &ctx)?;
            }
            filter.totals.print()
        }
        _ => Err(USAGE.into()),
    }
}

/// Where passed units go.
struct Forward {
    socket: UdpSocket,
    to: SocketAddr,
}

impl Forward {
    fn to(addr: &str) -> Result<Forward, String> {
        let bad = |e: &dyn std::fmt::Display| format!("--forward {addr}: {e}");
        let host = addr.strip_prefix("udp:").ok_or("--forward takes udp:<host:port>")?;
        let to = host.to_socket_addrs().map_err(|e| bad(&e))?.next().ok_or_else(|| bad(&"no address"))?;
        let socket = UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).map_err(|e| bad(&e))?;
        Ok(Forward { socket, to })
    }
}

#[derive(Default, PartialEq, Clone)]
struct Totals {
    passed: u64,
    blocked: u64,
    by_reason: BTreeMap<String, u64>,
}

impl Totals {
    fn print(&self) -> Result<(), String> {
        let line = json!({"totals": {"passed": self.passed, "blocked": self.blocked, "by_reason": self.by_reason}});
        writeln!(io::stdout().lock(), "{line}").map_err(|e| format!("write failed: {e}"))
    }
}

struct Filter<'a> {
    adapter: &'static dyn Adapter,
    reg: &'a Registry,
    forward: Option<Forward>,
    totals: Totals,
}

impl Filter<'_> {
    /// Check each unit of one datagram (or file), print a line for each blocked one (`line`
    /// with the reasons added, and `hex` when `line` has `received_at`), and forward the passed
    /// ones together.
    fn datagram(&mut self, line: Value, units: &[&[u8]], ctx: &Context) -> Result<(), String> {
        let mut passed = Vec::new();
        for unit in units {
            match check(self.adapter, unit, ctx, self.reg) {
                Ok(()) => {
                    self.totals.passed += 1;
                    passed.extend_from_slice(unit);
                }
                Err(reasons) => {
                    self.totals.blocked += 1;
                    for k in reasons.iter().map(key).collect::<BTreeSet<_>>() {
                        *self.totals.by_reason.entry(k).or_default() += 1;
                    }
                    let mut line = line.clone();
                    if line.get("received_at").is_some() {
                        line["hex"] = json!(hex(unit));
                    }
                    line["reasons"] = json!(reasons);
                    writeln!(io::stdout().lock(), "{line}").map_err(|e| format!("write failed: {e}"))?;
                }
            }
        }
        if let Some(f) = self.forward.as_ref().filter(|_| !passed.is_empty()) {
            f.socket.send_to(&passed, f.to).map_err(|e| format!("forward {}: {e}", f.to))?;
        }
        Ok(())
    }

    /// Read datagrams from `addr` until stopped, each stamped with the time it arrived.
    fn listen(&mut self, addr: &str, ctx: &Context) -> Result<(), String> {
        let mut feed = Listener::bind(addr, self.adapter.id())?;
        let (mut printed, mut last) = (Totals::default(), std::time::Instant::now());
        loop {
            if let Some((at, from, bytes)) = feed.next()? {
                let ctx = Context { received_at: Tri::Present(at), ..ctx.clone() };
                self.datagram(json!({"input": from, "received_at": at}), &units(self.adapter, &bytes), &ctx)?;
            }
            if self.totals != printed && last.elapsed().as_secs() >= 1 {
                self.totals.print()?;
                (printed, last) = (self.totals.clone(), std::time::Instant::now());
            }
        }
    }
}

/// Whether `unit` passes ingest whole, or is a sound MAVLink frame Pidgin does not map, and if
/// neither, every distinct reason its records failed.
fn check(adapter: &dyn Adapter, unit: &[u8], ctx: &Context, reg: &Registry) -> Result<(), Vec<Reason>> {
    if adapter.id() == "mavlink" && mavlink::is_unmapped_message(unit) {
        return Ok(());
    }
    let report = run(adapter, unit, ctx, reg);
    if report.accepted() {
        return Ok(());
    }
    let mut reasons: Vec<Reason> = report.outcomes.iter().flat_map(|o| o.reasons()).cloned().collect();
    reasons.sort();
    reasons.dedup();
    Err(reasons)
}

/// `"<code> <path>"`, array indexes written `*`, so one bad field counts under one key however
/// many aircraft or records it shows up in.
fn key(r: &Reason) -> String {
    let path: Vec<&str> = r
        .path
        .split('/')
        .map(|s| if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) { "*" } else { s })
        .collect();
    format!("{} {}", r.code.as_str(), path.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Duration;

    fn fixture(name: &str) -> Vec<u8> {
        fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/adapters/mavlink/in").join(name)).unwrap()
    }

    fn setup() -> (Registry, Context) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let reg =
            Registry::from_json(&fs::read(root.join("spec/v0/examples/registry.fictional.json")).unwrap()).unwrap();
        let ctx = Context::from_json(&fs::read(root.join("fixtures/adapters/context.json")).unwrap()).unwrap();
        (reg, ctx)
    }

    /// The frames pymavlink wrote (ci/mavlink/fixtures.py) pass, and every one of them with any
    /// single bit flipped is blocked: CRC-16 catches every single-bit error, and a flip in the
    /// magic byte, length or flags breaks the framing before the checksum is read.
    #[test]
    fn every_single_bit_flip_of_a_pymavlink_frame_is_blocked() {
        let (reg, ctx) = setup();
        let mavlink = by_id("mavlink").unwrap();
        for name in [
            "v1-heading-west.bin",
            "v2-climbing-north-east.bin",
            "v2-heading-unknown.bin",
            "v2-hover-truncated.bin",
            "heartbeat-not-mapped.bin",
            "system-time.bin",
        ] {
            let frame = fixture(name);
            assert_eq!(check(mavlink, &frame, &ctx, &reg), Ok(()), "{name}");
            for bit in 0..frame.len() * 8 {
                let mut flipped = frame.clone();
                flipped[bit / 8] ^= 1 << (bit % 8);
                assert!(check(mavlink, &flipped, &ctx, &reg).is_err(), "{name}, bit {bit} flipped, passed");
            }
        }
    }

    /// Good frames around a corrupt one in one datagram: the good ones reach the forward
    /// address together, the same bytes in the same order, and the corrupt one is counted
    /// under its reason.
    #[test]
    fn passed_frames_go_on_byte_for_byte_and_a_blocked_one_says_why() {
        let (reg, ctx) = setup();
        let mavlink = by_id("mavlink").unwrap();
        let out = UdpSocket::bind("127.0.0.1:0").unwrap();
        out.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let forward = Forward::to(&format!("udp:{}", out.local_addr().unwrap())).unwrap();
        let mut filter = Filter { adapter: mavlink, reg: &reg, forward: Some(forward), totals: Totals::default() };
        let (a, bad, b) =
            (fixture("v1-heading-west.bin"), fixture("bad-checksum.bin"), fixture("v2-hover-truncated.bin"));
        let datagram = [a.as_slice(), &bad, &b].concat();
        let line = json!({"input": "test", "received_at": 0});
        filter.datagram(line, &units(mavlink, &datagram), &ctx).unwrap();
        let mut buf = [0u8; 2048];
        let n = out.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], [a, b].concat().as_slice());
        let want = Totals { passed: 2, blocked: 1, by_reason: [("bad_format /crc".to_owned(), 1)].into() };
        assert!(filter.totals == want);
    }

    /// pymavlink's heartbeat, its message ID changed to one no MAVLink dialect defines (999999):
    /// its checksum cannot be checked, so it is blocked and the ID named.
    #[test]
    fn a_message_no_dialect_defines_is_blocked_by_name() {
        let (reg, ctx) = setup();
        let mut frame = fixture("heartbeat-not-mapped.bin");
        frame[7..10].copy_from_slice(&999_999u32.to_le_bytes()[..3]);
        let reasons = check(by_id("mavlink").unwrap(), &frame, &ctx, &reg).unwrap_err();
        assert_eq!(key(&reasons[0]), "not_allowed_value /msgid");
        assert!(reasons[0].detail.starts_with("message 999999 "), "{}", reasons[0].detail);
    }

    /// One bad field counts once per blocked unit, however many records show it.
    #[test]
    fn a_reason_key_names_the_field_not_the_record() {
        let r =
            |path: &str| Reason { path: path.into(), code: pidgin_core::ReasonCode::OutOfRange, detail: String::new() };
        assert_eq!(key(&r("/aircraft/12/track")), key(&r("/aircraft/3/track")));
        assert_eq!(key(&r("/aircraft/12/track")), "out_of_range /aircraft/*/track");
    }

    /// The shipped example names only real flags, and its registry and context exist.
    #[test]
    fn the_example_config_reads() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/edge-filter/mavlink.json");
        let flags: BTreeMap<_, _> = FLAGS.config(&file).unwrap().into_iter().collect();
        assert_eq!(flags["--adapter"], "mavlink");
        assert!(Path::new(&flags["--registry"]).is_file() && Path::new(&flags["--context"]).is_file());
    }
}
