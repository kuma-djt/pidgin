//! Inputs for the CLIs: the registry, and files read in an order that never depends on the
//! file system.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use pidgin_core::Registry;

/// Read and check a registry. The error is every line to print.
pub fn registry(path: &str) -> Result<Registry, String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read registry {path}: {e}"))?;
    Registry::from_json(&bytes).map_err(|reasons| {
        let lines: Vec<String> =
            reasons.iter().map(|r| format!("registry: {} {} {}", r.code.as_str(), r.path, r.detail)).collect();
        lines.join("\n")
    })
}

/// Every file under each argument, recursively, as `(name, bytes)` sorted by name. Names use
/// forward slashes on every platform. The error names the path that failed.
pub fn read_all(args: &[String]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files = Vec::new();
    for a in args {
        collect(Path::new(a), &mut files).map_err(|e| format!("cannot read {a}: {e}"))?;
    }
    let mut out = files
        .iter()
        .map(|f| fs::read(f).map(|b| (display_name(f), b)).map_err(|e| format!("cannot read {}: {e}", f.display())))
        .collect::<Result<Vec<_>, _>>()?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Files under `path`, recursively. Directories are read in sorted order.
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
