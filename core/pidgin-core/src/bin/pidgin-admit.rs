//! `pidgin-admit --registry <file> <file-or-dir>...`
//!
//! Admits every input file and writes one JSON line per file to stdout, in sorted path
//! order: `{"input": <name>, "outcome": ...}`. A summary goes to stderr. Output depends only
//! on the input bytes, the file names and the registry, so two runs hash the same.
//!
//! Exit codes: 0 when every input was processed (accepted or quarantined), 2 on usage or
//! I/O errors.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pidgin_core::{Outcome, Registry, admit, canonical_json};

fn usage() -> ExitCode {
    eprintln!("usage: pidgin-admit --registry <registry.json> <file-or-dir>...");
    ExitCode::from(2)
}

/// Files under `path`, recursively, sorted. Directories are read in sorted order so the
/// result never depends on the file system's listing order.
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

/// The name written to output: forward slashes on every platform.
fn display_name(p: &Path) -> String {
    p.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(flag), Some(reg_path)) = (args.first(), args.get(1)) else {
        return usage();
    };
    if flag != "--registry" || args.len() < 3 {
        return usage();
    }
    let reg = match fs::read(reg_path) {
        Ok(bytes) => match Registry::from_json(&bytes) {
            Ok(reg) => reg,
            Err(reasons) => {
                for r in reasons {
                    eprintln!("registry: {} {} {}", r.code.as_str(), r.path, r.detail);
                }
                return ExitCode::from(2);
            }
        },
        Err(e) => {
            eprintln!("cannot read registry {reg_path}: {e}");
            return ExitCode::from(2);
        }
    };

    let mut files = Vec::new();
    for a in &args[2..] {
        if let Err(e) = collect(Path::new(a), &mut files) {
            eprintln!("cannot read {a}: {e}");
            return ExitCode::from(2);
        }
    }
    files.sort_by_key(|p| display_name(p));

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let (mut accepted, mut quarantined) = (0usize, 0usize);
    for f in &files {
        let bytes = match fs::read(f) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("cannot read {}: {e}", f.display());
                return ExitCode::from(2);
            }
        };
        let outcome = admit(&bytes, &reg);
        match &outcome {
            Outcome::Accepted { .. } => accepted += 1,
            Outcome::Quarantined { .. } => quarantined += 1,
        }
        let line = canonical_json(&outcome).and_then(|body| {
            let name = serde_json::to_string(&display_name(f))?;
            // Splice the input name in as the first key: {"input":..., <outcome fields>}.
            let mut line = format!("{{\"input\":{name},").into_bytes();
            line.extend_from_slice(body.get(1..).unwrap_or_default());
            line.push(b'\n');
            Ok(line)
        });
        let written = match line {
            Ok(line) => out.write_all(&line),
            Err(e) => {
                eprintln!("cannot serialize outcome for {}: {e}", f.display());
                return ExitCode::from(2);
            }
        };
        if let Err(e) = written {
            eprintln!("write failed: {e}");
            return ExitCode::from(2);
        }
    }
    eprintln!("{} inputs: {accepted} accepted, {quarantined} quarantined", files.len());
    ExitCode::SUCCESS
}
