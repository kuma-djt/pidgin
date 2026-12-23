#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use pidgin_adapters::Context;
use pidgin_core::Registry;
use serde_json::Value;

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

pub fn read(rel: &str) -> Vec<u8> {
    let p = repo_root().join(rel);
    fs::read(&p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
}

/// With `PIDGIN_BLESS=1`, tests rewrite generated files instead of comparing. Test-only:
/// the runtime never reads the environment.
pub fn bless() -> bool {
    std::env::var_os("PIDGIN_BLESS").is_some_and(|v| v == "1")
}

/// Compare `got` with the committed file at `rel`, or rewrite it when blessing.
pub fn golden(rel: &str, got: &[u8]) {
    let p = repo_root().join(rel);
    if bless() {
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        fs::write(&p, got).expect("write");
        return;
    }
    let want = fs::read(&p).unwrap_or_default();
    assert!(
        want == got,
        "{rel} is out of date; rerun with PIDGIN_BLESS=1 and review the diff.\n--- got ---\n{}",
        String::from_utf8_lossy(got)
    );
}

pub fn registry() -> Registry {
    Registry::from_json(&read("spec/v0/examples/registry.fictional.json")).expect("example registry is valid")
}

/// The ingest context the adapter fixtures run with.
pub const CONTEXT: &str = "fixtures/adapters/context.sites.json";

pub fn context() -> Context {
    Context::from_json(&read(CONTEXT)).expect("fixture context is valid")
}

pub fn manifest() -> Value {
    serde_json::from_slice(&read("fixtures/manifest.json")).expect("manifest is JSON")
}

/// Manifest entries for adapter inputs: (adapter id, input path, expect object).
pub fn adapter_fixtures() -> Vec<(String, String, Value)> {
    manifest()["fixtures"]
        .as_array()
        .expect("fixtures array")
        .iter()
        .filter_map(|e| {
            let adapter = e.get("adapter")?.as_str()?.to_owned();
            Some((adapter, e["path"].as_str().expect("path").to_owned(), e["expect"].clone()))
        })
        .collect()
}

/// Every file under `dir`, as paths relative to `base` with forward slashes, sorted.
pub fn files_under(base: &Path, dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else { continue };
        for e in entries {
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
