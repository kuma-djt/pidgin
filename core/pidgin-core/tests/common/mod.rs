#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use pidgin_core::Registry;

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Compare `got` with the committed file at `rel`, or write it there when PIDGIN_BLESS=1.
pub fn golden(rel: &str, got: &[u8]) {
    let p = repo_root().join(rel);
    if std::env::var_os("PIDGIN_BLESS").is_some_and(|v| v == "1") {
        fs::write(&p, got).expect("write");
        return;
    }
    let want = fs::read(&p).unwrap_or_default();
    assert!(want == got, "{rel} is out of date; rerun with PIDGIN_BLESS=1 and review the diff");
}

pub fn read(rel: &str) -> Vec<u8> {
    let p = repo_root().join(rel);
    fs::read(&p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
}

pub fn registry() -> Registry {
    Registry::from_json(&read("spec/v0/examples/registry.fictional.json")).expect("example registry is valid")
}

/// Every file under `dir`, as paths relative to `base` with forward slashes, sorted.
pub fn files_under(base: &Path, dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).expect("readable dir") {
            let p = e.expect("dir entry").path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(base).expect("under base");
                out.push(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"));
            }
        }
    }
    out.sort();
    out
}
