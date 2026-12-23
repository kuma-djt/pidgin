//! `pidgin-admit --registry <file> <file-or-dir>...`
//!
//! Admits every input file and writes one JSON line per file to stdout, in sorted path
//! order: `{"input": <name>, "outcome": ...}`. A summary goes to stderr. Output depends only
//! on the input bytes, the file names and the registry, so two runs hash the same.
//!
//! Exit codes: 0 when every input was processed (accepted or quarantined), 2 on usage or
//! I/O errors.

#[path = "common/inputs.rs"]
mod inputs;

use std::io::{self, Write};
use std::process::ExitCode;

use pidgin_core::{Outcome, admit, canonical_json};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [flag, reg_path, paths @ ..] = args.as_slice() else {
        return fail("usage: pidgin-admit --registry <registry.json> <file-or-dir>...");
    };
    if flag != "--registry" || paths.is_empty() {
        return fail("usage: pidgin-admit --registry <registry.json> <file-or-dir>...");
    }
    let reg = match inputs::registry(reg_path) {
        Ok(reg) => reg,
        Err(e) => return fail(e),
    };
    let files = match inputs::read_each(paths).and_then(Iterator::collect::<Result<Vec<_>, _>>) {
        Ok(f) => f,
        Err(e) => return fail(e),
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let (mut accepted, mut quarantined) = (0usize, 0usize);
    for (name, bytes) in &files {
        let outcome = admit(bytes, &reg);
        match &outcome {
            Outcome::Accepted { .. } => accepted += 1,
            Outcome::Quarantined { .. } => quarantined += 1,
        }
        let line = canonical_json(&outcome).and_then(|body| {
            let name = serde_json::to_string(name)?;
            // Splice the input name in as the first key: {"input":..., <outcome fields>}.
            let mut line = format!("{{\"input\":{name},").into_bytes();
            line.extend_from_slice(body.get(1..).unwrap_or_default());
            line.push(b'\n');
            Ok(line)
        });
        let written = match line {
            Ok(line) => out.write_all(&line),
            Err(e) => return fail(format!("cannot serialize outcome for {name}: {e}")),
        };
        if let Err(e) = written {
            return fail(format!("write failed: {e}"));
        }
    }
    eprintln!("{} inputs: {accepted} accepted, {quarantined} quarantined", files.len());
    ExitCode::SUCCESS
}
