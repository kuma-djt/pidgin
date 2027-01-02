//! `pidgin-learn --name <feed> --tracks <air|ground|sea-surface|subsurface|space>
//!  --registry <file> --context <file> --out <dir> [--id <pointer>] [--leave-out <targets>]
//!  <recording>... [--config <file>]`
//!
//! Works out how to read a JSON feed Pidgin has no adapter for, from a recording of it, and
//! saves the answer as a mapping `pidgin-tak --mapping` runs. It starts nothing and sends
//! nothing.
//!
//! A recording has one line for each message:
//! `{"received_at": {"s": <s since 1970>, "ns": <0..999999999>}, "message": {...}}`. The vehicle
//! has to move in it, with a turn or two, until the end. Several files are read as one recording.
//!
//! The operator says what no check can show: the feed's name, what it tracks, and the marking its
//! records carry (the context's). `--id` names the field that tells one vehicle from another, as
//! a JSON pointer (`/header/id`); without it every message makes one track. `--leave-out` saves
//! without a field more than one reading still fits: `space.speed`, `space.course` or
//! `time.observed_at`, several separated by commas.
//!
//! `<dir>` gets `report.md`, one page saying what is proven, what is not and why, and
//! `mapping.json` when the position is proven. Files already there are never replaced. The report
//! goes to stdout too. Output depends only on the inputs.
//!
//! Exit codes: 0 when a mapping was saved, 1 when there is none to save, 2 on usage or I/O
//! errors.

#[path = "common/flags.rs"]
mod flags;
#[path = "../../../core/pidgin-core/src/bin/common/inputs.rs"]
mod inputs;

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use pidgin_adapters::learn::{MAY_LEAVE_OUT, Operator, Recorded, learn};
use pidgin_adapters::{Context, by_id};
use pidgin_core::declaration::TRACKS;

use flags::Flags;

const USAGE: &str = "usage: pidgin-learn --name <feed> --tracks <air|ground|sea-surface|subsurface|space> --registry <file> --context <file> --out <dir> [--id <pointer>] [--leave-out <targets>] <recording>... [--config <file>]";
const FLAGS: Flags = Flags {
    usage: USAGE,
    names: &["--name", "--tracks", "--registry", "--context", "--out", "--id", "--leave-out", "--config"],
    files: &["--registry", "--context", "--out"],
};

fn main() -> ExitCode {
    match start() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn start() -> Result<bool, String> {
    let (flags, paths) = FLAGS.parse(std::env::args().skip(1))?;
    let need = |name: &str| flags.get(name).map(String::as_str).ok_or_else(|| USAGE.to_owned());
    if paths.is_empty() {
        return Err(USAGE.into());
    }
    let (name, tracks) = (need("--name")?, need("--tracks")?);
    if name.is_empty() || by_id(name).is_some() {
        return Err(format!("--name {name:?}: give the feed a name of its own, not an adapter's"));
    }
    if !TRACKS.contains(&tracks) {
        return Err(USAGE.into());
    }
    let leave_out: BTreeSet<&str> = flags.get("--leave-out").map(|l| l.split(',').collect()).unwrap_or_default();
    if let Some(t) = leave_out.iter().find(|t| !MAY_LEAVE_OUT.contains(t)) {
        return Err(format!("--leave-out {t}: only {} can be left out", MAY_LEAVE_OUT.join(", ")));
    }
    let reg = inputs::registry(need("--registry")?)?;
    let path = need("--context")?;
    let context = fs::read(path).map_err(|e| e.to_string()).and_then(|b| Context::from_json(&b));
    let context = context.map_err(|e| format!("context {path}: {e}"))?;
    let mut recorded = Vec::new();
    for file in inputs::read_each(&paths)? {
        let (file, bytes) = file?;
        for (i, line) in bytes.split(|b| *b == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
            recorded.push(Recorded::from_json(line).map_err(|e| format!("{file} line {}: {e}", i + 1))?);
        }
    }

    let op = Operator { name, tracks, context: &context, id: flags.get("--id").map(String::as_str), leave_out };
    let learned = learn(&recorded, &op, &reg);
    let out = Path::new(need("--out")?);
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    // The mapping goes last: one that is there has its report beside it.
    let files = [("report.md", Some(learned.report.as_bytes())), ("mapping.json", learned.mapping.as_deref())];
    if let Some((f, _)) = files.iter().find(|(f, _)| out.join(f).exists()) {
        return Err(format!("{} is already there; give another --out", out.join(f).display()));
    }
    for (file, bytes) in files {
        let path = out.join(file);
        if let Some(bytes) = bytes {
            fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    io::stdout().write_all(learned.report.as_bytes()).map_err(|e| format!("write failed: {e}"))?;
    Ok(learned.mapping.is_some())
}
