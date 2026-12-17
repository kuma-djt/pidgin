//! Every adapter, against its fixtures, its field table and its declaration.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use pidgin_adapters::{Adapter, Target, all, build, by_id, fields, run};
use pidgin_core::{Declaration, sha256_hex};
use serde_json::Value;

use common::{adapter_fixtures, context, files_under, golden, manifest, read, registry, repo_root};

fn report_bytes(a: &dyn Adapter, path: &str) -> Vec<u8> {
    let report = run(a, &read(&format!("fixtures/{path}")), &context(), &registry());
    let mut out = serde_json::to_vec_pretty(&report).expect("report serializes");
    out.push(b'\n');
    out
}

#[test]
fn fixtures_match_their_expected_outputs() {
    for (id, path, expect) in adapter_fixtures() {
        let a = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        let output = expect["output"].as_str().unwrap_or_else(|| panic!("{path}: expect.output"));
        golden(&format!("fixtures/{output}"), &report_bytes(a, &path));

        let report = run(a, &read(&format!("fixtures/{path}")), &context(), &registry());
        let kind = expect["round_trip"].as_str().unwrap_or_else(|| panic!("{path}: expect.round_trip"));
        match (kind, &report.round_trip) {
            ("quarantined", None) => {
                assert!(report.outcomes.iter().any(|o| !o.reasons().is_empty()), "{path}: a quarantine has reasons");
            }
            ("byte_exact", Some(rt)) => {
                assert!(rt.byte_exact && rt.differences.is_empty(), "{path}: {:?}", rt.differences);
            }
            ("named_differences", Some(rt)) => {
                assert!(!rt.byte_exact && !rt.differences.is_empty(), "{path}: a difference must be named");
            }
            (kind, rt) => panic!("{path}: expected {kind}, got {rt:?} with {:?}", report.outcomes),
        }
        if let Some(rt) = &report.round_trip {
            assert!(rt.encode_errors.is_empty(), "{path}: {:?}", rt.encode_errors);
            assert_eq!(rt.fields_recovered, rt.fields_total, "{path}: lossless rate below 100%: {:?}", rt.differences);
        }
    }
}

#[test]
fn lossless_rate_is_100_percent_for_every_adapter() {
    let mut per: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for (id, path, _) in adapter_fixtures() {
        let report = run(by_id(&id).expect("adapter"), &read(&format!("fixtures/{path}")), &context(), &registry());
        let e = per.entry(id).or_default();
        if let Some(rt) = report.round_trip {
            e.0 += rt.fields_total;
            e.1 += rt.fields_recovered;
            e.2 += 1;
        }
    }
    for a in all() {
        let (total, recovered, units) = per.get(a.id()).copied().unwrap_or_default();
        println!("{}: lossless {recovered}/{total} fields over {units} round-tripped fixtures", a.id());
        assert!(units > 0 && total > 0, "{}: no round-tripped fixtures", a.id());
        assert_eq!(recovered, total, "{}: lossless rate below 100%", a.id());
    }
}

#[test]
fn every_adapter_fixture_is_listed_with_its_expected_output() {
    let root = repo_root().join("fixtures");
    let listed: BTreeMap<String, String> = adapter_fixtures().into_iter().map(|(id, p, _)| (p, id)).collect();
    let roles: BTreeSet<String> = manifest()["fixtures"]
        .as_array()
        .expect("array")
        .iter()
        .filter(|e| e.get("role").is_some())
        .map(|e| e["path"].as_str().expect("path").to_owned())
        .collect();
    for a in all() {
        let ins = files_under(&root, &root.join(format!("adapters/{}/in", a.id())));
        assert!(!ins.is_empty(), "{}: no fixtures", a.id());
        for p in ins {
            assert_eq!(
                listed.get(&p).map(String::as_str),
                Some(a.id()),
                "{p}: manifest entry with adapter {:?}",
                a.id()
            );
        }
        for p in files_under(&root, &root.join(format!("adapters/{}/expected", a.id()))) {
            assert!(roles.contains(&p), "{p}: manifest entry with role expected_output");
        }
    }
}

#[test]
fn every_source_field_has_a_rule() {
    for (id, path, _) in adapter_fixtures() {
        let a = by_id(&id).expect("adapter");
        let Ok(fields) = a.source_fields(&read(&format!("fixtures/{path}"))) else { continue };
        for (p, _) in fields {
            assert!(fields::rule_for(a.fields(), &p).is_some(), "{path}: source field {p} has no rule");
        }
    }
}

#[test]
fn field_docs_are_generated_from_the_tables() {
    for a in all() {
        let doc = fields::render(a.id(), a.public_specs(), a.fields());
        golden(&format!("adapters/fields/{}.md", a.id()), doc.as_bytes());
        let pointers: Vec<_> = a.fields().iter().map(|r| r.pointer).collect();
        let unique: BTreeSet<_> = pointers.iter().collect();
        assert_eq!(unique.len(), pointers.len(), "{}: a field rule is listed twice", a.id());
        for r in a.fields() {
            assert!(!r.meaning.is_empty(), "{}: {} has no meaning", a.id(), r.pointer);
        }
    }
}

#[test]
fn declarations_validate_and_cover_every_field() {
    let reg = registry();
    for a in all() {
        let bytes = a.declaration();
        assert_eq!(bytes, read(&format!("adapters/declarations/{}.json", a.id())), "{}: declaration", a.id());
        if let Err(r) = Declaration::from_json(bytes, &reg) {
            panic!("{}: declaration rejected: {r:?}", a.id());
        }
        let v: Value = serde_json::from_slice(bytes).expect("JSON");
        if common::bless() {
            // Point the declaration at the current field table; rebuild and bless again after.
            let old = v["source"]["schema_hash"].as_str().expect("schema_hash");
            let text = String::from_utf8_lossy(bytes).replace(old, &build::schema_hash(*a));
            golden(&format!("adapters/declarations/{}.json", a.id()), text.as_bytes());
            continue;
        }
        assert_eq!(v["source"]["system"], a.id());
        assert_eq!(v["mapping"]["id"], format!("{}-to-pidgin", a.id()));
        assert_eq!(
            v["source"]["schema_hash"].as_str(),
            Some(build::schema_hash(*a).as_str()),
            "{}: declaration schema_hash must be the hash of the rendered field table",
            a.id()
        );

        // Every non-framing rule appears exactly once: mapped under its target, or passthrough.
        let mut declared: BTreeMap<String, String> = BTreeMap::new();
        for f in v["fields"].as_array().expect("fields") {
            for s in f["source"].as_array().expect("source") {
                let s = s.as_str().expect("pointer").to_owned();
                assert!(declared.insert(s.clone(), f["target"].as_str().expect("target").to_owned()).is_none(), "{s}");
            }
        }
        for s in v["passthrough"].as_array().expect("passthrough") {
            let s = s.as_str().expect("pointer").to_owned();
            assert!(declared.insert(s.clone(), "passthrough".into()).is_none(), "{s} listed twice");
        }
        let rules: BTreeMap<String, String> = a
            .fields()
            .iter()
            .filter_map(|r| match r.target {
                Target::Primitive(t) => Some((r.pointer.to_owned(), t.to_owned())),
                Target::Passthrough => Some((r.pointer.to_owned(), "passthrough".to_owned())),
                Target::Framing => None,
            })
            .collect();
        assert_eq!(declared, rules, "{}: declaration and field table disagree", a.id());
    }
}

#[test]
fn two_runs_give_identical_output_hashes() {
    let once = || {
        let mut all_bytes = Vec::new();
        for (id, path, _) in adapter_fixtures() {
            all_bytes.extend(report_bytes(by_id(&id).expect("adapter"), &path));
        }
        sha256_hex(&all_bytes)
    };
    assert_eq!(once(), once());
}
