//! The spec examples and every fixture in fixtures/manifest.json behave as the spec says.

mod common;

use std::collections::BTreeSet;

use pidgin_core::{Declaration, Outcome, Registry, admit};
use serde_json::Value;

use common::{files_under, read, registry, repo_root};

fn manifest() -> Value {
    serde_json::from_slice(&read("fixtures/manifest.json")).expect("manifest is JSON")
}

#[test]
fn every_fixture_has_a_manifest_entry_with_an_origin() {
    let m = manifest();
    let entries = m["fixtures"].as_array().expect("fixtures array");
    let listed: BTreeSet<String> = entries.iter().map(|e| e["path"].as_str().expect("path").to_owned()).collect();
    assert_eq!(listed.len(), entries.len(), "a fixture is listed twice");

    let root = repo_root().join("fixtures");
    let on_disk: BTreeSet<String> =
        files_under(&root, &root).into_iter().filter(|p| p != "manifest.json" && p != "README.md").collect();
    let unlisted: Vec<_> = on_disk.difference(&listed).collect();
    let missing: Vec<_> = listed.difference(&on_disk).collect();
    assert!(unlisted.is_empty(), "fixtures without a manifest entry: {unlisted:?}");
    assert!(missing.is_empty(), "manifest entries without a file: {missing:?}");

    for e in entries {
        let origin = &e["origin"];
        let synthetic = origin["synthetic"].as_str().is_some_and(|s| !s.is_empty());
        let public = origin["public_source"].as_str().is_some_and(|s| s.starts_with("https://"))
            && origin["license"].is_string();
        assert!(synthetic ^ public, "{}: origin must be synthetic or a public https source with a license", e["path"]);
    }
}

#[test]
fn fixtures_produce_their_expected_outcomes() {
    let reg = registry();
    for e in manifest()["fixtures"].as_array().expect("fixtures array") {
        let path = e["path"].as_str().expect("path");
        // Adapter inputs, their expected reports and the adapter context are checked by the
        // adapters crate's tests; only envelope fixtures are admitted here.
        if e.get("adapter").is_some() || e.get("role").is_some() {
            continue;
        }
        let outcome = admit(&read(&format!("fixtures/{path}")), &reg);
        match (&e["expect"], &outcome) {
            (Value::String(s), Outcome::Accepted { .. }) if s == "accepted" => {}
            (Value::Object(q), Outcome::Quarantined { reasons, .. }) => {
                let want: BTreeSet<&str> =
                    q["quarantined"].as_array().expect("codes").iter().map(|c| c.as_str().expect("code")).collect();
                let got: BTreeSet<&str> = reasons.iter().map(|r| r.code.as_str()).collect();
                assert_eq!(got, want, "{path}: reason codes");
                assert!(reasons.iter().all(|r| !r.detail.is_empty()), "{path}: every reason explains itself");
            }
            (want, got) => panic!("{path}: expected {want}, got {:?}", got.reasons()),
        }
    }
}

#[test]
fn quarantine_keeps_the_original_bytes() {
    use base64::Engine;
    let input = read("fixtures/conformance/malformed/garbage.bin");
    let Outcome::Quarantined { raw_b64, input_sha256, .. } = admit(&input, &registry()) else {
        panic!("garbage must be quarantined");
    };
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(raw_b64).unwrap(), input);
    assert_eq!(input_sha256, pidgin_core::sha256_hex(&input));
}

#[test]
fn accepted_envelope_round_trips() {
    let reg = registry();
    for path in ["spec/v0/examples/envelope.valid.json", "fixtures/conformance/valid/unknowns-everywhere.json"] {
        let Outcome::Accepted { envelope, .. } = admit(&read(path), &reg) else {
            panic!("{path} must be accepted");
        };
        let again = serde_json::to_vec(&envelope).unwrap();
        let Outcome::Accepted { envelope: second, .. } = admit(&again, &reg) else {
            panic!("{path}: canonical form must be accepted");
        };
        assert_eq!(envelope, second, "{path}");
    }
}

#[test]
fn registries_in_the_repo_are_fictional_and_valid() {
    let root = repo_root();
    let mut found = 0;
    for dir in ["spec", "fixtures"] {
        for rel in files_under(&root, &root.join(dir)) {
            let name = rel.rsplit('/').next().unwrap_or_default();
            if !(name.starts_with("registry") && name.ends_with(".json")) {
                continue;
            }
            found += 1;
            let reg = Registry::from_json(&read(&rel)).unwrap_or_else(|r| panic!("{rel}: {r:?}"));
            assert_eq!(reg.non_fictional(), vec![], "{rel}: real marking tables are never committed");
        }
    }
    assert!(found > 0, "expected at least one registry file");
}

#[test]
fn registry_rejects_bad_equivalences() {
    let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/registry.fictional.json")).unwrap();
    v["equivalences"][0]["levels"][0]["to"] = "TOP".into();
    v["equivalences"][0]["signed_by"] = "".into();
    v["schemes"][1]["fictional"] = false.into();
    let codes: Vec<_> =
        Registry::from_json(&serde_json::to_vec(&v).unwrap()).unwrap_err().iter().map(|r| r.code.as_str()).collect();
    assert_eq!(codes, ["marking_level_unknown", "empty_value"]); // sorted by path
}

#[test]
fn registry_rejects_unknown_controls_and_a_second_table_for_one_pair() {
    let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/registry.fictional.json")).unwrap();
    v["equivalences"][0]["dissem"][0]["to"] = "NO-FAX".into();
    let mut second = v["equivalences"][0].clone();
    second["id"] = "rur-to-syl-again".into();
    second["dissem"] = serde_json::json!([]);
    v["equivalences"].as_array_mut().unwrap().push(second);
    let reasons = Registry::from_json(&serde_json::to_vec(&v).unwrap()).unwrap_err();
    let got: Vec<_> = reasons.iter().map(|r| (r.path.as_str(), r.code.as_str())).collect();
    assert_eq!(got, [("/equivalences/0/dissem/0/to", "marking_control_unknown"), ("/equivalences/1", "duplicate")]);
}

fn declaration_codes(edit: impl FnOnce(&mut Value)) -> Vec<String> {
    let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/declaration.ais.json")).unwrap();
    edit(&mut v);
    match Declaration::from_json(&serde_json::to_vec(&v).unwrap(), &registry()) {
        Ok(_) => vec![],
        Err(reasons) => reasons.iter().map(|r| r.code.as_str().to_owned()).collect(),
    }
}

#[test]
fn example_declaration_is_valid() {
    assert_eq!(declaration_codes(|_| {}), Vec::<String>::new());
}

#[test]
fn declaration_requires_units_and_references() {
    // Altitude without a reference: declared, never assumed.
    let codes = declaration_codes(|v| {
        v["fields"].as_array_mut().unwrap().push(serde_json::json!({
            "target": "space.altitude", "source": ["/alt"], "declared": {"unit": "ft"},
            "transforms": [], "hypotheses": [], "evidence": [], "status": "proposed"
        }));
    });
    assert_eq!(codes, ["reading_missing"]);
    assert_eq!(declaration_codes(|v| v["fields"][1]["declared"]["datum"] = "NAD27".into()), ["not_allowed_value"]);
    assert_eq!(declaration_codes(|v| v["fields"][1]["declared"]["colour"] = "red".into()), ["reading_unexpected"]);
    assert_eq!(declaration_codes(|v| v["fields"][4]["declared"]["zone"] = "+25:00".into()), ["not_allowed_value"]);
}

#[test]
fn declaration_rejects_bad_structure() {
    assert_eq!(declaration_codes(|v| v["fields"][2]["transforms"][0]["to"] = "deg".into()), ["unit_mismatch"]);
    assert_eq!(
        declaration_codes(|v| v["fields"][2]["transforms"][0] = serde_json::json!({"op": "eval", "code": "rm -rf"})),
        ["not_allowed_value"]
    );
    assert_eq!(declaration_codes(|v| v["surprise"] = 1.into()), ["unknown_field"]);
    // A linear scale is declared in full, and a scale of 0 is no reading at all.
    let linear = |t: Value| declaration_codes(|v| v["fields"][2]["transforms"][0] = t);
    assert_eq!(linear(serde_json::json!({"op": "linear", "scale": 0.5, "offset": -96})), Vec::<String>::new());
    assert_eq!(linear(serde_json::json!({"op": "linear", "scale": 0, "offset": 1})), ["not_allowed_value"]);
    assert_eq!(linear(serde_json::json!({"op": "linear", "scale": 2})), ["missing_required"]);
    let codes = declaration_codes(|v| v["fields"][2]["target"] = "space.position".into());
    assert!(codes.contains(&"duplicate".to_owned()) && codes.contains(&"reading_missing".to_owned()), "{codes:?}");
    assert_eq!(declaration_codes(|v| v["source"]["public_spec"]["url"] = "http://example.com".into()), ["bad_format"]);
    assert_eq!(declaration_codes(|v| v["default_marking"]["scheme"] = "ATLANTIS".into()), ["marking_scheme_unknown"]);
}

/// A feed with no public documentation has no link to give, and the operator says what it tracks.
#[test]
fn a_source_may_have_no_public_spec_and_say_what_it_tracks() {
    let source = |key: &str, value: Option<Value>| {
        declaration_codes(|v| {
            let source = v["source"].as_object_mut().unwrap();
            source.remove(key);
            source.extend(value.map(|value| (key.to_owned(), value)));
        })
    };
    assert_eq!(source("public_spec", None), Vec::<String>::new());
    assert_eq!(source("public_spec", Some(serde_json::json!({"title": "", "url": "https://x"}))), ["empty_value"]);
    assert_eq!(source("tracks", Some("air".into())), Vec::<String>::new());
    assert_eq!(source("tracks", Some("drone".into())), ["not_allowed_value"]);
}

#[test]
fn north_and_east_speeds_make_speed_or_course_only() {
    let field = |target: &str, sources: Value, declared: Value| {
        declaration_codes(|v| {
            let fields = v["fields"].as_array_mut().unwrap();
            fields.retain(|f| f["target"] != target);
            fields.push(serde_json::json!({
                "target": target, "source": sources, "declared": declared,
                "transforms": [{"op": "north_east_to_speed_course"}],
                "hypotheses": [], "evidence": [], "status": "proposed"
            }));
        })
    };
    let (ne, mps) = (serde_json::json!(["/vn", "/ve"]), serde_json::json!({"unit": "m/s"}));
    let course = serde_json::json!({"angle_unit": "deg", "reference": "true"});
    assert_eq!(field("space.speed", ne.clone(), mps.clone()), Vec::<String>::new());
    assert_eq!(field("space.course", ne.clone(), course), Vec::<String>::new());
    assert_eq!(field("space.speed", serde_json::json!(["/vn"]), mps), ["not_allowed_value"]);
    let altitude = serde_json::json!({"unit": "m", "reference": "HAE"});
    assert_eq!(field("space.altitude", ne, altitude), ["not_allowed_value"]);
}

#[test]
fn approval_needs_supporting_evidence() {
    // Remove the only evidence from the approved speed field.
    assert_eq!(
        declaration_codes(|v| v["fields"][2]["evidence"] = serde_json::json!([])),
        ["approval_without_evidence"]
    );
    // Evidence that refutes the declared reading blocks approval.
    assert_eq!(
        declaration_codes(|v| v["fields"][2]["evidence"][0]["verdict"] = "refutes".into()),
        ["approval_without_evidence"]
    );
    // Evidence must name a real hypothesis.
    assert_eq!(
        declaration_codes(|v| v["fields"][2]["evidence"][0]["hypothesis"] = "ghost".into()),
        ["evidence_dangling", "approval_without_evidence"]
    );
    assert_eq!(declaration_codes(|v| v["fields"][2]["evidence"][0]["records_fit"] = 501.into()), ["out_of_range"]);
    assert_eq!(declaration_codes(|v| v["fields"][3]["status"] = "tested".into()), ["approval_without_evidence"]);
    // An alternative identical to the declared reading tests nothing.
    assert_eq!(declaration_codes(|v| v["fields"][2]["hypotheses"][0]["reading"]["unit"] = "kn".into()), ["duplicate"]);
}
