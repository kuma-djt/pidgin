//! Same input, same bytes out: the double-run hash check, in-process.
//! CI also runs the pidgin-admit binary twice and compares hashes across processes.

mod common;

use pidgin_core::{admit, canonical_json, sha256_hex};

use common::{files_under, read, registry, repo_root};

fn run_once() -> String {
    let reg = registry();
    let root = repo_root();
    let mut all = Vec::new();
    for rel in files_under(&root, &root.join("fixtures/conformance")) {
        all.extend(canonical_json(&admit(&read(&rel), &reg)).expect("outcome serializes"));
        all.push(b'\n');
    }
    sha256_hex(&all)
}

#[test]
fn two_runs_give_identical_output_hashes() {
    assert_eq!(run_once(), run_once());
}

#[test]
fn reason_order_does_not_depend_on_key_order() {
    let reg = registry();
    let a = br#"{"zzz": 1, "spec_version": "1", "aaa": 2}"#;
    let b = br#"{"aaa": 2, "spec_version": "1", "zzz": 1}"#;
    assert_eq!(admit(a, &reg).reasons(), admit(b, &reg).reasons());
}
