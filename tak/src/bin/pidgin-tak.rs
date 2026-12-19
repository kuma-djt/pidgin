//! `pidgin-tak --adapter <id> --registry <file> --context <file> --partner <code> --scheme <id>
//!  --stale-after <seconds> [--msl-geoid egm96] [--send <host:port> --server-name <name> --ca <pem> --cert <pem>
//!  --key <pem>] <file-or-dir>...`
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
//! Exit codes: 0 when every input was processed (and sent), 2 on usage, I/O or TLS errors.

#[path = "../../../core/pidgin-core/src/bin/common/inputs.rs"]
mod inputs;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use pidgin_adapters::geoid::Geoid;
use pidgin_adapters::tak::{self, Sent, Target};
use pidgin_adapters::{Context, by_id};
use pidgin_core::Egress;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

const USAGE: &str = "usage: pidgin-tak --adapter <id> --registry <file> --context <file> --partner <code> --scheme <id> --stale-after <seconds> [--msl-geoid egm96] [--send <host:port> --server-name <name> --ca <pem> --cert <pem> --key <pem>] <file-or-dir>...";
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
];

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
    if paths.is_empty() {
        return Err(USAGE.into());
    }

    let mut counts = BTreeMap::<&str, usize>::new();
    let mut out = io::stdout().lock();
    for (name, bytes) in inputs::read_all(&paths)? {
        let records = tak::unit(adapter, &bytes, &ctx, &reg, &egress, target);
        for r in &records {
            let (result, event) = match r {
                Sent::Sent { event, .. } => ("sent", Some(event)),
                Sent::Quarantined { .. } => ("quarantined", None),
                Sent::Held { .. } => ("held", None),
                Sent::Refused { .. } => ("refused", None),
            };
            *counts.entry(result).or_default() += 1;
            if let (Some(server), Some(event)) = (server.as_mut(), event) {
                server.write_all(event.as_bytes()).map_err(|e| format!("send failed: {e}"))?;
            }
        }
        let line = serde_json::json!({"input": name, "records": records});
        writeln!(out, "{line}").map_err(|e| format!("write failed: {e}"))?;
    }
    if let Some(server) = server {
        close(server).map_err(|e| format!("send failed: {e}"))?;
    }
    eprintln!("{}: {counts:?}", adapter.id());
    Ok(())
}

/// TAK's ping. The server answers it with a pong (`t-x-c-t-r`) after the events sent before it,
/// on the same connection, so the pong confirms TAK has taken every event.
const PING: &str = "<event version='2.0' uid='pidgin-tak-ping' type='t-x-c-t' how='m-g' time='1970-01-01T00:00:00Z' start='1970-01-01T00:00:00Z' stale='1970-01-01T00:00:00Z'><point lat='0' lon='0' hae='0' ce='9999999' le='9999999'/><detail/></event>";

/// Ping, wait for the pong, then close. Closing earlier loses events: TAK drops what it has
/// not processed when a connection closes, and nothing else acknowledges an event.
fn close(mut server: StreamOwned<ClientConnection, TcpStream>) -> io::Result<()> {
    server.write_all(PING.as_bytes())?;
    server.flush()?;
    server.sock.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut seen = Vec::new();
    let mut buf = [0u8; 4096];
    while !seen.windows(9).any(|w| w == b"t-x-c-t-r") {
        match server.read(&mut buf)? {
            0 => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "TAK closed before answering the ping")),
            n => seen.extend_from_slice(&buf[..n]),
        }
    }
    server.conn.send_close_notify();
    server.flush()
}

/// Flags (each takes one value) and the remaining paths.
fn parse(args: impl Iterator<Item = String>) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    let (mut flags, mut paths) = (BTreeMap::new(), Vec::new());
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        if FLAGS.contains(&a.as_str()) {
            let v = args.next().ok_or(USAGE)?;
            if flags.insert(a, v).is_some() {
                return Err(USAGE.into());
            }
        } else if a.starts_with("--") {
            return Err(USAGE.into());
        } else {
            paths.push(a);
        }
    }
    Ok((flags, paths))
}

/// A TLS stream to the server, trusting only `ca` and presenting `cert` and `key`.
fn connect(
    addr: &str,
    server_name: &str,
    ca: &str,
    cert: &str,
    key: &str,
) -> Result<StreamOwned<ClientConnection, TcpStream>, String> {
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
