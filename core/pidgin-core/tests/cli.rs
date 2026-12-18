//! The CLIs' exact output on the committed fixtures, checked on every OS CI runs. The
//! double-run hash job shows two runs agree; this shows they agree with a reviewed answer.

mod common;

use std::process::Command;

use common::{golden, repo_root};

const REG: &str = "spec/v0/examples/registry.fictional.json";
const INPUTS: [&str; 2] = ["fixtures/conformance", "spec/v0/examples/envelope.valid.json"];

/// stdout, then stderr after a marker line. The run must succeed.
fn output(bin: &str, args: &[&str]) -> Vec<u8> {
    let out = Command::new(bin).args(args).current_dir(repo_root()).output().expect("runs");
    assert!(out.status.success(), "{bin} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    [out.stdout, b"--- stderr ---\n".to_vec(), out.stderr].concat()
}

#[test]
fn pidgin_admit_output_matches_the_committed_answer() {
    let args = [&["--registry", REG][..], &INPUTS].concat();
    golden("fixtures/cli/pidgin-admit.out", &output(env!("CARGO_BIN_EXE_pidgin-admit"), &args));
}

#[test]
fn pidgin_release_output_matches_the_committed_answer_for_each_partner() {
    for (partner, scheme) in [("RUR", "RURITANIA"), ("SYL", "SYLDAVIA")] {
        let args = [&["--registry", REG, "--partner", partner, "--scheme", scheme][..], &INPUTS].concat();
        golden(
            &format!("fixtures/cli/pidgin-release-{partner}.out"),
            &output(env!("CARGO_BIN_EXE_pidgin-release"), &args),
        );
    }
}
