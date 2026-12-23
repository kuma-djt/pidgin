//! `pidgin-zmeta --adapter <id> --registry <file> --context <file> --partner <code> --scheme <id>
//!  --producer <name> --platform-id <id> <file-or-dir>...`
//!
//! Runs every input through ingest, release toward one partner, and the ZMeta mapping
//! (`pidgin_adapters::zmeta`), and writes one JSON line per input to stdout, in sorted path
//! order: `{"input": <name>, "records": [...]}`, every record sent (with its ZMeta event),
//! quarantined, held or refused, with reasons. Two runs over the same inputs hash the same.
//!
//! Exit codes: 0 when every input was processed, 2 on usage or I/O errors.

#[path = "../../../core/pidgin-core/src/bin/common/inputs.rs"]
mod inputs;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::process::ExitCode;

use pidgin_adapters::zmeta::{self, Target};
use pidgin_adapters::{Context, Sent, by_id};
use pidgin_core::Egress;

const USAGE: &str = "usage: pidgin-zmeta --adapter <id> --registry <file> --context <file> --partner <code> --scheme <id> --producer <name> --platform-id <id> <file-or-dir>...";
const FLAGS: &[&str] =
    &["--adapter", "--registry", "--context", "--partner", "--scheme", "--producer", "--platform-id"];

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
    let mut flags = BTreeMap::new();
    let mut paths = Vec::new();
    let mut args = std::env::args().skip(1);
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
    let need = |name: &str| flags.get(name).cloned().ok_or_else(|| USAGE.to_owned());
    let adapter = by_id(&need("--adapter")?).ok_or(USAGE)?;
    let reg = inputs::registry(&need("--registry")?)?;
    let ctx_path = need("--context")?;
    let mut ctx = fs::read(&ctx_path)
        .map_err(|e| e.to_string())
        .and_then(|b| Context::from_json(&b))
        .map_err(|e| format!("context {ctx_path}: {e}"))?;
    let egress = Egress::new(&need("--partner")?, &need("--scheme")?, &reg).map_err(|reasons| {
        reasons
            .iter()
            .map(|r| format!("egress: {} {} {}", r.code.as_str(), r.path, r.detail))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let target = Target { producer: need("--producer")?, platform_id: need("--platform-id")? };
    if paths.is_empty() {
        return Err(USAGE.into());
    }

    let mut counts = BTreeMap::<&str, usize>::new();
    let mut out = io::stdout().lock();
    for (name, bytes) in inputs::read_each(&paths)?.collect::<Result<Vec<_>, _>>()? {
        ctx.mavlink_clocks.read(&bytes);
        let records = zmeta::unit(adapter, &bytes, &ctx, &reg, &egress, &target);
        for r in &records {
            let result = match r {
                Sent::Sent { .. } => "sent",
                Sent::Quarantined { .. } => "quarantined",
                Sent::Held { .. } => "held",
                Sent::Refused { .. } => "refused",
            };
            *counts.entry(result).or_default() += 1;
        }
        let line = serde_json::json!({"input": name, "records": records});
        writeln!(out, "{line}").map_err(|e| format!("write failed: {e}"))?;
    }
    eprintln!("{}: {counts:?}", adapter.id());
    Ok(())
}
