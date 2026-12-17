//! `pidgin-release --registry <file> --partner <code> --scheme <id> <file-or-dir>...`
//!
//! Admits every input, decides what may leave toward one partner in its scheme, and writes
//! one JSON report to stdout. The report leads with the evidence: every record and field held
//! for releasability and why. Output depends only on the inputs, their names, the registry and
//! the egress, so two runs hash the same.
//!
//! Exit codes: 0 when every input was processed, 2 on usage, registry or I/O errors.

#[path = "common/inputs.rs"]
mod inputs;

use std::fs;
use std::io::{self, Write};
use std::process::ExitCode;

use pidgin_core::report::report;
use pidgin_core::{Egress, Registry};

const USAGE: &str = "usage: pidgin-release --registry <registry.json> --partner <code> --scheme <id> <file-or-dir>...";

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [f1, reg_path, f2, partner, f3, scheme, paths @ ..] = args.as_slice() else {
        return fail(USAGE);
    };
    if (f1.as_str(), f2.as_str(), f3.as_str()) != ("--registry", "--partner", "--scheme") || paths.is_empty() {
        return fail(USAGE);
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
        Err(e) => return fail(format!("cannot read registry {reg_path}: {e}")),
    };
    let egress = match Egress::new(partner, scheme, &reg) {
        Ok(e) => e,
        Err(reasons) => {
            for r in reasons {
                eprintln!("egress: {} {} {}", r.code.as_str(), r.path, r.detail);
            }
            return ExitCode::from(2);
        }
    };
    let files = match inputs::read_all(paths) {
        Ok(f) => f,
        Err(e) => return fail(e),
    };

    let rep = report(&files, &reg, &egress);
    let mut body = match serde_json::to_vec_pretty(&rep) {
        Ok(b) => b,
        Err(e) => return fail(format!("cannot serialize report: {e}")),
    };
    body.push(b'\n');
    if let Err(e) = io::stdout().lock().write_all(&body) {
        return fail(format!("write failed: {e}"));
    }
    let c = &rep.evidence.counts;
    eprintln!(
        "{} inputs toward {} in {}: {} released ({} with fields withheld), {} held, {} quarantined; {} fields withheld",
        c.inputs,
        egress.partner(),
        egress.scheme(),
        c.released,
        c.released_partial,
        c.held_records,
        c.quarantined,
        c.held_fields
    );
    ExitCode::SUCCESS
}
