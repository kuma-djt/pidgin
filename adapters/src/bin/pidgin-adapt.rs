//! `pidgin-adapt --adapter <id> --registry <file> --context <file>
//!  (<file-or-dir>... | --listen (udp:<host:port> | serial:<port>)) [--config <file>]`
//!
//! Runs every input file through the adapter and back, and writes one JSON line per file to
//! stdout, in sorted path order: `{"input": <name>, <report>}`. A summary with the lossless
//! rate goes to stderr. Output depends only on the inputs, their names, the registry and the
//! context, so two runs hash the same.
//!
//! With `--listen` it reads a live feed instead, until stopped, and writes the same line for each
//! source unit as it arrives: `input` is the sender, and each record's `received_at` is the time
//! the unit arrived, in place of the context's. Each datagram is cut into units as
//! `pidgin-tak --listen` cuts it (a MAVLink datagram into its frames); `--listen serial:<port>`
//! reads a MeshCore companion radio, one unit per packet it hears. A line with `dropped` or
//! `skipped_bytes` in place of a report counts input that never became a unit, as in `pidgin-tak`.
//! The records are the full ones, before any release decision: they are for a reader on this
//! node, not for a partner.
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

use std::fs;
use std::io::{self, Write};
use std::process::ExitCode;

use pidgin_adapters::{Adapter, Context, Report, by_id, run};
use pidgin_core::{Registry, Tri};

use flags::Flags;
use live::{Listener, units};

const USAGE: &str = "usage: pidgin-adapt --adapter <id> --registry <file> --context <file> (<file-or-dir>... | --listen (udp:<host:port> | serial:<port>)) [--config <file>]";
const FLAGS: Flags = Flags {
    usage: USAGE,
    names: &["--adapter", "--registry", "--context", "--listen", "--config"],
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
    match (flags.get("--listen"), paths.is_empty()) {
        (Some(addr), true) => listen(adapter, addr, ctx, &reg),
        (None, false) => files(adapter, &paths, ctx, &reg),
        _ => Err(USAGE.into()),
    }
}

/// Read units from `addr` until stopped, each stamped with the time it arrived.
fn listen(adapter: &dyn Adapter, addr: &str, mut ctx: Context, reg: &Registry) -> Result<(), String> {
    let mut feed = Listener::bind(addr, adapter.id())?;
    loop {
        if let Some((at, from, bytes)) = feed.next()? {
            ctx.received_at = Tri::Present(at);
            for unit in units(adapter, &bytes) {
                ctx.mavlink_clocks.read(unit);
                print(&from, &run(adapter, unit, &ctx, reg))?;
            }
        }
    }
}

fn files(adapter: &dyn Adapter, paths: &[String], mut ctx: Context, reg: &Registry) -> Result<(), String> {
    let files = inputs::read_each(paths)?;
    let inputs = files.len();
    let (mut round_tripped, mut quarantined, mut partial, mut units_quarantined, mut total, mut recovered) =
        (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for file in files {
        let (name, bytes) = file?;
        ctx.mavlink_clocks.read(&bytes);
        let report = run(adapter, &bytes, &ctx, reg);
        let bad = report.outcomes.iter().filter(|o| !o.is_accepted()).count();
        units_quarantined += bad;
        match &report.round_trip {
            Some(rt) => {
                round_tripped += 1;
                total += rt.fields_total;
                recovered += rt.fields_recovered;
            }
            None if bad < report.outcomes.len() => partial += 1,
            None => quarantined += 1,
        }
        print(&name, &report)?;
    }
    eprintln!(
        "{}: {inputs} inputs, {round_tripped} round-tripped, {partial} partly quarantined, {quarantined} quarantined; {units_quarantined} records quarantined; lossless {recovered}/{total} fields",
        adapter.id()
    );
    Ok(())
}

/// One unit's line: its file or sender, then the report's own fields in their order.
fn print(input: &str, report: &Report) -> Result<(), String> {
    #[derive(serde::Serialize)]
    struct Line<'a> {
        input: &'a str,
        #[serde(flatten)]
        report: &'a Report,
    }
    let line = serde_json::to_string(&Line { input, report }).map_err(|e| format!("cannot serialize {input}: {e}"))?;
    writeln!(io::stdout().lock(), "{line}").map_err(|e| format!("write failed: {e}"))
}
