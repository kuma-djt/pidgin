//! `pidgin-adapt --adapter <id> --registry <file> --context <file> <file-or-dir>...`
//!
//! Runs every input file through the adapter and back, and writes one JSON line per file to
//! stdout, in sorted path order: `{"input": <name>, <report>}`. A summary with the lossless
//! rate goes to stderr. Output depends only on the inputs, their names, the registry and the
//! context, so two runs hash the same.
//!
//! Exit codes: 0 when every input was processed, 2 on usage or I/O errors.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pidgin_adapters::{Context, all, by_id, run};
use pidgin_core::Registry;

fn usage() -> ExitCode {
    let ids: Vec<_> = all().iter().map(|a| a.id()).collect();
    eprintln!("usage: pidgin-adapt --adapter <{}> --registry <file> --context <file> <file-or-dir>...", ids.join("|"));
    ExitCode::from(2)
}

/// Files under `path`, recursively, sorted, independent of the file system's listing order.
fn collect(path: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    if path.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(path)?.map(|e| e.map(|e| e.path())).collect::<Result<_, _>>()?;
        entries.sort();
        for e in entries {
            collect(&e, out)?;
        }
    } else {
        out.push(path.to_path_buf());
    }
    Ok(())
}

fn display_name(p: &Path) -> String {
    p.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(id), Some(reg_path), Some(ctx_path)) =
        (flag(&args, "--adapter"), flag(&args, "--registry"), flag(&args, "--context"))
    else {
        return usage();
    };
    let Some(adapter) = by_id(id) else {
        return usage();
    };
    let inputs: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            !matches!(args.get(i.wrapping_sub(1)).map(String::as_str), Some("--adapter" | "--registry" | "--context"))
        })
        .map(|(_, a)| a)
        .filter(|a| !a.starts_with("--"))
        .collect();
    if inputs.is_empty() {
        return usage();
    }
    let reg = match fs::read(reg_path).map_err(|e| e.to_string()).and_then(|b| {
        Registry::from_json(&b)
            .map_err(|r| r.iter().map(|r| format!("{} {} {}", r.code.as_str(), r.path, r.detail)).collect())
    }) {
        Ok(reg) => reg,
        Err(e) => {
            eprintln!("registry {reg_path}: {e}");
            return ExitCode::from(2);
        }
    };
    let ctx = match fs::read(ctx_path).map_err(|e| e.to_string()).and_then(|b| Context::from_json(&b)) {
        Ok(ctx) => ctx,
        Err(e) => {
            eprintln!("context {ctx_path}: {e}");
            return ExitCode::from(2);
        }
    };

    let mut files = Vec::new();
    for a in inputs {
        if let Err(e) = collect(Path::new(a), &mut files) {
            eprintln!("cannot read {a}: {e}");
            return ExitCode::from(2);
        }
    }
    files.sort_by_key(|p| display_name(p));

    let mut out = io::stdout().lock();
    let (mut round_tripped, mut quarantined, mut partial, mut units_quarantined, mut total, mut recovered) =
        (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for f in &files {
        let bytes = match fs::read(f) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("cannot read {}: {e}", f.display());
                return ExitCode::from(2);
            }
        };
        let report = run(adapter, &bytes, &ctx, &reg);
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
        let line = serde_json::to_vec(&report).and_then(|body| {
            let name = serde_json::to_string(&display_name(f))?;
            let mut line = format!("{{\"input\":{name},").into_bytes();
            line.extend_from_slice(body.get(1..).unwrap_or_default());
            line.push(b'\n');
            Ok(line)
        });
        let written = match line {
            Ok(line) => out.write_all(&line),
            Err(e) => {
                eprintln!("cannot serialize report for {}: {e}", f.display());
                return ExitCode::from(2);
            }
        };
        if let Err(e) = written {
            eprintln!("write failed: {e}");
            return ExitCode::from(2);
        }
    }
    eprintln!(
        "{id}: {} inputs, {round_tripped} round-tripped, {partial} partly quarantined, {quarantined} quarantined; {units_quarantined} records quarantined; lossless {recovered}/{total} fields",
        files.len()
    );
    ExitCode::SUCCESS
}
