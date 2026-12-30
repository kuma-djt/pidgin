//! Every adapter, against its fixtures, its field table and its declaration.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::UdpSocket;
use std::process::{Command, Stdio};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use pidgin_adapters::{Adapter, Means, Target, all, build, by_id, fields, run};
use pidgin_core::envelope::SourceId;
use pidgin_core::{Declaration, Outcome, sha256_hex};
use serde_json::Value;

use common::{CONTEXT, adapter_fixtures, context, files_under, golden, manifest, read, registry, repo_root};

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
            ("partial", None) => {
                let quarantined = report.outcomes.iter().filter(|o| !o.is_accepted()).count();
                assert!(
                    quarantined > 0 && quarantined < report.outcomes.len(),
                    "{path}: some units quarantined, not all"
                );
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

/// The envelope requires both times; it may say unknown, never omit one. A field rule that
/// reads a missing time as absent builds an envelope that cannot be written.
#[test]
fn no_rule_leaves_a_required_time_absent() {
    for a in all() {
        for f in a.fields() {
            if matches!(f.target, Target::Primitive("time.observed_at" | "time.received_at")) {
                let absent = f.specials.iter().find(|s| s.means == Means::Absent);
                assert!(absent.is_none(), "{} {}: {absent:?}", a.id(), f.pointer);
            }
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

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex")).collect()
}

fn find(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    (0..=hay.len().saturating_sub(needle.len())).filter(|&i| hay[i..].starts_with(needle)).collect()
}

fn envelope_of(o: &Outcome) -> Value {
    let Outcome::Accepted { envelope, .. } = o else { panic!("accepted") };
    serde_json::to_value(envelope).expect("serializes")
}

/// The triage loop for a stream: a document with one bad unit delivers its good units now and
/// quarantines the bad one alone. The quarantine entry alone is enough to find the unit in
/// its document (its bytes occur there exactly once, and every reason points inside one unit),
/// fix it in place, and run the document again: then every unit is accepted, and the units
/// that were already good come out byte for byte the same, record_id included.
#[test]
fn a_quarantined_unit_goes_through_triage_on_its_own() {
    let mut checked = 0;
    for (id, path, expect) in adapter_fixtures() {
        let a = by_id(&id).expect("adapter");
        let src = read(&format!("fixtures/{path}"));
        let first = run(a, &src, &context(), &registry());
        if expect["round_trip"] != "partial" {
            continue;
        }
        assert_eq!(first.input_sha256, sha256_hex(&src), "{path}: the report names its document");
        let mut bad = vec![];
        for (i, o) in first.outcomes.iter().enumerate() {
            let Outcome::Quarantined { input_sha256, raw_b64, reasons } = o else { continue };
            let raw = BASE64.decode(raw_b64).expect("base64");
            assert_eq!(input_sha256, &sha256_hex(&raw), "{path}: unit hash is the hash of its bytes");
            assert_eq!(find(&src, &raw).len(), 1, "{path}: unit {i}'s bytes occur once in the document");
            let units: BTreeSet<String> =
                reasons.iter().map(|r| r.path.split('/').take(3).collect::<Vec<_>>().join("/")).collect();
            assert_eq!(units.len(), 1, "{path}: every reason is inside one unit: {units:?}");
            bad.push(i);
        }
        assert!(!bad.is_empty(), "{path}: a partial fixture quarantines a unit");

        let fix = &expect["triage_fix"];
        let (from, to) =
            (hex(fix["from_hex"].as_str().expect("from_hex")), hex(fix["to_hex"].as_str().expect("to_hex")));
        let at = find(&src, &from);
        assert_eq!(at.len(), 1, "{path}: the fix applies in exactly one place");
        let mut fixed = src[..at[0]].to_vec();
        fixed.extend_from_slice(&to);
        fixed.extend_from_slice(&src[at[0] + from.len()..]);
        if id.starts_with("cat") {
            let len = u16::try_from(fixed.len()).expect("LEN").to_be_bytes();
            fixed[1..3].copy_from_slice(&len);
        }
        let again = run(a, &fixed, &context(), &registry());
        assert!(again.outcomes.iter().all(Outcome::is_accepted), "{path}: after the fix: {:?}", again.outcomes);
        assert_eq!(again.outcomes.len(), first.outcomes.len(), "{path}: same units");
        for (i, (o1, o2)) in first.outcomes.iter().zip(&again.outcomes).enumerate() {
            if !bad.contains(&i) {
                // Same envelope, record_id included: a rerun after triage never sends a
                // delivered record again under a new ID.
                assert_eq!(envelope_of(o1), envelope_of(o2), "{path}: good unit {i} is unchanged by the fix");
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 6, "one partial fixture each for adsb, cat048 and cat062, three for krakensdr");
}

/// A unit that decodes but fails at the core boundary goes to triage with its own source
/// bytes and the core's reasons, never with the envelope the adapter generated. A marking the
/// registry does not know makes every decoded unit fail there.
#[test]
fn a_unit_the_core_rejects_goes_to_triage_with_its_source_bytes() {
    let ctx =
        pidgin_adapters::Context { marking: serde_json::json!({"scheme": "NOWHERE", "level": "OPEN"}), ..context() };
    let mut units = 0;
    for (id, path, _) in adapter_fixtures() {
        let src = read(&format!("fixtures/{path}"));
        let a = by_id(&id).expect("adapter");
        let Ok(decoded) = a.decode(&src, &ctx) else { continue };
        let report = run(a, &src, &ctx, &registry());
        for (o, d) in report.outcomes.iter().zip(&decoded) {
            let pidgin_adapters::Decoded::Envelope(_) = d else { continue };
            let Outcome::Quarantined { raw_b64, reasons, .. } = o else { panic!("{path}: accepted") };
            let raw = BASE64.decode(raw_b64).expect("base64");
            assert_eq!(find(&src, &raw).len(), 1, "{path}: quarantined bytes are a unit of the document");
            assert!(reasons.iter().any(|r| r.path.starts_with("/releasability")), "{path}: {reasons:?}");
            units += 1;
        }
    }
    assert!(units > 30, "{units} units");
}

/// Across every adapter fixture, two records share a record_id only when they are the same
/// record: an ID never stands for two different envelopes.
#[test]
fn a_record_id_never_names_two_different_records() {
    let mut seen: BTreeMap<String, (String, Value)> = BTreeMap::new();
    let mut shared = 0;
    for (id, path, _) in adapter_fixtures() {
        let report = run(by_id(&id).expect("adapter"), &read(&format!("fixtures/{path}")), &context(), &registry());
        for (i, o) in report.outcomes.iter().enumerate() {
            if !o.is_accepted() {
                continue;
            }
            let env = envelope_of(o);
            let rid = env["record_id"].as_str().expect("record_id").to_owned();
            let at = format!("{path} record {i}");
            match seen.get(&rid) {
                Some((first, other)) => {
                    assert_eq!(other, &env, "{rid} names different records at {first} and {at}");
                    shared += 1;
                }
                None => {
                    seen.insert(rid, (at, env));
                }
            }
        }
    }
    assert!(seen.len() > 30, "{} records", seen.len());
    // one-bad-record.ast starts with record 0 of two-records.ast, received at the same time and
    // in the same place: the same record. Its record 1 sits at index 2 there, so it differs.
    // krakensdr's blank-line.csv and not-utf8-row.csv are uca-three-channels.csv with its
    // middle row broken: their rows 0 and 2 are the same records.
    assert_eq!(shared, 5, "only the deliberate repeats share an ID");
}

/// The AIS encoder never writes a value it cannot represent: a speed or course past its field,
/// or one that would land on a sentinel, is an encode error, never the low bits of the value
/// or "not available". Every speed it does write decodes back to the same tenth of a knot.
#[test]
fn ais_encode_refuses_values_its_fields_cannot_hold() {
    let a = by_id("ais").expect("ais");
    let base = first_envelope("ais", "fixtures/adapters/ais/in/type1-under-way.nmea");
    let with_speed = |mps: f64| {
        let mut e = base.clone();
        let pidgin_core::Tri::Present(s) = &mut e.space else { panic!("space") };
        s.speed_mps = pidgin_core::Tri::Present(mps);
        e
    };
    let kn = 1852.0 / 3600.0;
    for (mps, ok) in [(100.0, false), (102.2 * kn, false), (102.3 * kn, false), (102.1 * kn, true), (0.0, true)] {
        let out = a.encode(&[with_speed(mps)]);
        assert_eq!(out.is_ok(), ok, "{mps} m/s: {out:?}");
        if let Err(r) = &out {
            assert!(r.iter().any(|r| r.code.as_str() == "out_of_range" && r.path == "/space/speed_mps"), "{r:?}");
        }
    }
    let mut written = 0;
    for tenth in 0..=1021 {
        let mps = f64::from(tenth) / 10.0 * kn;
        let bytes = a.encode(&[with_speed(mps)]).expect("in range");
        let back = a.decode(&bytes, &context()).expect("decodes");
        let pidgin_adapters::Decoded::Envelope(v) = &back[0] else { panic!("envelope") };
        let got = v["space"]["speed_mps"].as_f64().expect("speed");
        assert_eq!((got / kn * 10.0).round() as i64, i64::from(tenth), "{tenth} tenths of a knot");
        written += 1;
    }
    assert_eq!(written, 1022);
}

/// The first envelope of an adapter fixture, accepted.
fn first_envelope(id: &str, path: &str) -> pidgin_core::Envelope {
    let decoded = by_id(id).expect("adapter").decode(&read(path), &context()).expect("decodes");
    let pidgin_adapters::Decoded::Envelope(v) = &decoded[0] else { panic!("envelope") };
    match pidgin_core::admit(&serde_json::to_vec(v).unwrap(), &registry()) {
        Outcome::Accepted { envelope, .. } => *envelope,
        other => panic!("{:?}", other.reasons()),
    }
}

fn with_altitude(mut env: pidgin_core::Envelope, m: f64) -> pidgin_core::Envelope {
    let pidgin_core::Tri::Present(s) = &mut env.space else { panic!("space") };
    let pidgin_core::Tri::Present(a) = &mut s.altitude else { panic!("altitude") };
    a.value_m = m;
    env
}

/// CoT writes 9999999 for an unknown hae (ATAK-CIV CotPoint.UNKNOWN). A known altitude that
/// would be written as that marker is an encode error, never "unknown" on the wire.
#[test]
fn cot_encode_never_writes_a_known_hae_as_unknown() {
    let a = by_id("cot").expect("cot");
    let base = first_envelope("cot", "fixtures/adapters/cot/in/track-canonical.xml");
    for (m, ok) in [(9_999_999.0, false), (9_999_999.04, false), (9_999_998.9, true), (9_999_999.1, true)] {
        let out = a.encode(&[with_altitude(base.clone(), m)]);
        assert_eq!(out.is_ok(), ok, "{m} m: {out:?}");
        if let Err(r) = &out {
            assert!(r.iter().any(|r| r.code.as_str() == "out_of_range" && r.path == "/space/altitude/value_m"));
        }
    }
}

/// aircraft.json carries numbers as JSON numbers with no width and no numeric sentinel
/// (unknown is null), so the ADS-B encoder has nothing to truncate: a large value comes back
/// exactly.
#[test]
fn adsb_encode_never_truncates_a_large_value() {
    let a = by_id("adsb").expect("adsb");
    let base = first_envelope("adsb", "fixtures/adapters/adsb/in/two-aircraft.json");
    for m in [1e7, 123_456.789, 9_999_999.0] {
        let bytes = a.encode(&[with_altitude(base.clone(), m)]).expect("JSON numbers have no width");
        let back = a.decode(&bytes, &context()).expect("decodes");
        let pidgin_adapters::Decoded::Envelope(v) = &back[0] else { panic!("envelope") };
        assert_eq!(v["space"]["altitude"]["value_m"].as_f64(), Some(m), "{m} m");
    }
}

/// MAVLink's alt is a signed 32-bit mm field: every value it can hold, both ends included,
/// is written back exactly, and one mm past either end is an encode error.
#[test]
fn mavlink_encode_keeps_the_full_altitude_range() {
    let a = by_id("mavlink").expect("mavlink");
    let base = first_envelope("mavlink", "fixtures/adapters/mavlink/in/v2-climbing-north-east.bin");
    for mm in [i32::MIN, -1, 0, i32::MAX] {
        let bytes = a.encode(&[with_altitude(base.clone(), f64::from(mm) / 1000.0)]).expect("fits the field");
        let back = a.decode(&bytes, &context()).expect("decodes");
        let pidgin_adapters::Decoded::Envelope(v) = &back[0] else { panic!("envelope") };
        assert_eq!(v["space"]["altitude"]["value_m"].as_f64(), Some(f64::from(mm) / 1000.0), "{mm} mm");
    }
    for mm in [i64::from(i32::MIN) - 1, i64::from(i32::MAX) + 1] {
        let out = a.encode(&[with_altitude(base.clone(), mm as f64 / 1000.0)]);
        assert!(out.is_err_and(|r| r.iter().any(|r| r.path == "/space/altitude/value_m")), "{mm} mm");
    }
}

/// A record may list the IDs other systems give the same entity. Every encoder writes the ID its
/// own system gave it, wherever that entry stands, and refuses a record where that is not one
/// entry. KrakenSDR's ID is the frequency, which its encoder takes from the detection.
#[test]
fn every_encoder_writes_its_own_systems_id() {
    let mut seen = BTreeSet::new();
    for (id, path, expect) in adapter_fixtures() {
        if expect["round_trip"] != "byte_exact" {
            continue;
        }
        let a = by_id(&id).expect("adapter");
        let src = read(&format!("fixtures/{path}"));
        let envelopes: Vec<_> = run(a, &src, &context(), &registry())
            .outcomes
            .into_iter()
            .map(|o| match o {
                Outcome::Accepted { envelope, .. } => *envelope,
                Outcome::Quarantined { reasons, .. } => panic!("{path}: {reasons:?}"),
            })
            .collect();
        // 200 is a valid MMSI, MAVLink system, track number and Batear detector.
        let entry = |system: &str| SourceId { system: system.into(), native_id: "200".into() };
        let with = |change: &dyn Fn(&mut Vec<SourceId>)| {
            let mut envelopes = envelopes.clone();
            envelopes.iter_mut().for_each(|e| change(&mut e.identity.crosswalk));
            a.encode(&envelopes)
        };
        assert_eq!(with(&|c| c.insert(0, entry("elsewhere"))).as_ref(), Ok(&src), "{path}: another system's ID first");
        if id != "krakensdr" {
            for (case, out) in [
                ("no entry of its own", with(&|c| *c = vec![entry("elsewhere")])),
                ("two entries of its own", with(&|c| c.push(entry(&id)))),
            ] {
                assert!(out.is_err_and(|r| r[0].path == "/identity/crosswalk"), "{path}: {case}");
            }
        }
        seen.insert(id);
    }
    assert_eq!(seen, all().iter().map(|a| a.id().to_owned()).collect(), "every adapter is checked");
}

/// A value taken out of a record, or made unknown, does not come back in the unit encoded from it:
/// an encoder refuses when another copy the record carries would be read in its place. Checked for
/// every value of every fixture, by reading the encoded unit back.
#[test]
fn a_value_taken_out_does_not_come_back() {
    let mut seen = BTreeSet::new();
    let mut came_back = BTreeSet::new();
    for (id, path, expect) in adapter_fixtures() {
        if expect["round_trip"] != "byte_exact" {
            continue;
        }
        let a = by_id(&id).expect("adapter");
        let src = read(&format!("fixtures/{path}"));
        let records: Vec<Value> = run(a, &src, &context(), &registry()).outcomes.iter().map(envelope_of).collect();
        for (k, record) in records.iter().enumerate() {
            let mut pointers = Vec::new();
            for group in ["/time/observed_at", "/time/valid_until", "/space", "/uncertainty", "/detection"] {
                members(record, group, &mut pointers);
            }
            let mut cases: Vec<Vec<String>> = pointers.into_iter().map(|p| vec![p]).collect();
            // Encoders that write the two as one velocity refuse either alone.
            cases.push(vec!["/space/speed_mps".into(), "/space/course".into()]);
            for (case, unknown) in cases.iter().flat_map(|c| [(c, false), (c, true)]) {
                let mut edited = records.clone();
                case.iter().for_each(|p| take_out(&mut edited[k], p, unknown));
                let admitted = edited.iter().map(|v| {
                    match pidgin_core::admit(&serde_json::to_vec(v).expect("serializes"), &registry()) {
                        Outcome::Accepted { envelope, .. } => Some(*envelope),
                        Outcome::Quarantined { .. } => None,
                    }
                });
                let Some(envelopes) = admitted.collect::<Option<Vec<_>>>() else { continue };
                let Ok(bytes) = a.encode(&envelopes) else { continue };
                seen.insert(id.clone());
                let Ok(back) = a.decode(&bytes, &context()) else { continue };
                let Some(pidgin_adapters::Decoded::Envelope(back)) = back.get(k) else { continue };
                let mut found = Vec::new();
                case.iter().for_each(|p| members(back, p, &mut found));
                found.retain(|p| !back.pointer(p).is_some_and(Value::is_object) && is_measured(p));
                came_back.extend(found.iter().map(|p| format!("{path}: {case:?} taken out, {p} read back")));
            }
        }
    }
    assert!(came_back.is_empty(), "{came_back:#?}");
    assert_eq!(seen, all().iter().map(|a| a.id().to_owned()).collect(), "every adapter is checked");
}

/// Whether the value at `pointer` comes from the source unit: not the unknown marker, a constant
/// of the format, or the sensor's site, which the operator's context gives.
fn is_measured(pointer: &str) -> bool {
    let given = ["$unknown", "datum", "reference", "modality", "classifier", "sensor"];
    !pointer.split('/').any(|part| given.contains(&part))
}

/// `pointer` and everything under it that `record` holds.
fn members(record: &Value, pointer: &str, out: &mut Vec<String>) {
    let Some(v) = record.pointer(pointer) else { return };
    out.push(pointer.to_owned());
    if let Value::Object(map) = v {
        map.keys().for_each(|k| members(record, &format!("{pointer}/{k}"), out));
    }
}

/// Remove the value at `pointer`, or make it unknown. Nothing happens where its group is not there.
fn take_out(record: &mut Value, pointer: &str, unknown: bool) {
    let (group, name) = pointer.rsplit_once('/').expect("a pointer");
    let Some(group) = record.pointer_mut(group).and_then(Value::as_object_mut) else { return };
    group.remove(name);
    if unknown {
        group.insert(name.to_owned(), serde_json::json!({"$unknown": true}));
    }
}

/// A dBFS level supplied for a Batear alarm whose own level was unknown (rms_db 0) is written,
/// not the kept 0. A level in another reference, or a pitch on the unknown bin, is refused.
#[test]
fn batear_encode_keeps_known_values_off_the_unknown_bytes() {
    let a = by_id("batear").expect("batear");
    let mut env = first_envelope("batear", "fixtures/adapters/batear/in/det-09-alarm-level-floor.json");
    let pidgin_core::Tri::Present(d) = &mut env.detection else { panic!("detection") };
    let pidgin_core::Tri::Present(s) = &mut d.signal else { panic!("signal") };
    assert_eq!(s.level, pidgin_core::Tri::Unknown);
    let level = |r| pidgin_core::Tri::Present(pidgin_core::envelope::Level { value_db: -40.0, reference: r });
    s.level = level(pidgin_core::Tri::Present("dBFS".into()));
    let out = String::from_utf8(a.encode(&[env.clone()]).expect("encodes")).unwrap();
    assert!(out.contains("\"rms_db\":56"), "{out}");
    // Batear writes dBFS only: no offset turns another reference into it.
    for r in [pidgin_core::Tri::Present("dB_SPL_20uPa".into()), pidgin_core::Tri::Unknown] {
        let mut other = env.clone();
        let pidgin_core::Tri::Present(d) = &mut other.detection else { panic!("detection") };
        let pidgin_core::Tri::Present(s) = &mut d.signal else { panic!("signal") };
        s.level = level(r);
        let out = a.encode(&[other]);
        assert!(out.is_err_and(|r| r.iter().any(|r| r.path == "/detection/signal/level/reference")));
    }
    // Bin 255 reads back as unknown, so a known pitch there is an encode error.
    let pidgin_core::Tri::Present(d) = &mut env.detection else { panic!("detection") };
    let pidgin_core::Tri::Present(s) = &mut d.signal else { panic!("signal") };
    s.center_freq_hz = pidgin_core::Tri::Present(255.0 * 15.625);
    let out = a.encode(&[env]);
    assert!(out.is_err_and(|r| r.iter().any(|r| r.path == "/detection/signal/center_freq_hz")));
}

/// pidgin-adapt's exact output over each adapter's fixtures, summary line included, checked on
/// every OS CI runs. The double-run hash job shows two runs agree; this shows they agree with
/// a reviewed answer.
#[test]
fn pidgin_adapt_output_matches_the_committed_answer_for_each_adapter() {
    for a in all() {
        let id = a.id();
        let dir = format!("fixtures/adapters/{id}/in");
        let args = ["--adapter", id, "--registry", "spec/v0/examples/registry.fictional.json"];
        let out = Command::new(env!("CARGO_BIN_EXE_pidgin-adapt"))
            .args(args)
            .args(["--context", CONTEXT, &dir])
            .current_dir(repo_root())
            .output()
            .expect("runs");
        assert!(out.status.success(), "{id}: {}", String::from_utf8_lossy(&out.stderr));
        golden(
            &format!("fixtures/cli/pidgin-adapt-{id}.out"),
            &[out.stdout, b"--- stderr ---\n".to_vec(), out.stderr].concat(),
        );
    }
}

/// A live feed prints the lines its units would print as files received at the same moment, byte
/// for byte but for `input`, so a reader built on recorded files reads the live feed unchanged.
/// Every MAVLink fixture goes in one datagram, SYSTEM_TIME before the positions it dates; the
/// truncated frame is left out, as its length field would claim the next frame's bytes.
#[test]
fn a_live_unit_prints_the_line_it_would_print_from_a_file() {
    let dir = std::env::temp_dir().join(format!("pidgin-adapt-live-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("mkdir");
    for a in all() {
        let id = a.id();
        let mut paths: Vec<String> = adapter_fixtures()
            .into_iter()
            .filter(|(i, ..)| i == id)
            .map(|(_, path, _)| format!("fixtures/{path}"))
            .collect();
        paths.sort();
        if id == "mavlink" {
            paths.retain(|p| !p.ends_with("truncated-frame.bin"));
        } else {
            paths.retain(|p| run(*a, &read(p), &context(), &registry()).accepted());
            paths.truncate(1);
        }
        let adapt = |context: &str| {
            let mut c = Command::new(env!("CARGO_BIN_EXE_pidgin-adapt"));
            c.args(["--adapter", id, "--registry", "spec/v0/examples/registry.fictional.json", "--context", context])
                .current_dir(repo_root());
            c
        };

        let mut live = adapt(CONTEXT)
            .args(["--listen", "udp:127.0.0.1:0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("runs");
        let mut said = String::new();
        BufReader::new(live.stderr.take().expect("piped")).read_line(&mut said).expect("stderr");
        let to = said.trim().strip_prefix(&format!("{id}: listening on udp:")).expect("says where it listens");
        let datagram: Vec<u8> = paths.iter().flat_map(|p| read(p)).collect();
        UdpSocket::bind("127.0.0.1:0").and_then(|s| s.send_to(&datagram, to)).expect("sends");
        let lines: Vec<String> = BufReader::new(live.stdout.take().expect("piped"))
            .lines()
            .take(paths.len())
            .collect::<Result<_, _>>()
            .expect("stdout");
        live.kill().and_then(|()| live.wait()).expect("stops");

        let report = |line: &str| line.split_once(",\"adapter\":").expect("a report").1.to_owned();
        let live: Vec<String> = lines.iter().map(|l| report(l)).collect();
        let at = lines
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).expect("JSON"))
            .find_map(|l| l.pointer("/outcomes/0/envelope/time/received_at").cloned())
            .expect("an accepted record");
        let mut ctx: Value = serde_json::from_slice(&read(CONTEXT)).expect("JSON");
        assert_ne!(ctx["received_at"], at, "{id}: stamped on arrival, not from the context");
        ctx["received_at"] = at;
        let file = dir.join(format!("{id}.json"));
        fs::write(&file, ctx.to_string()).expect("write");
        let out = adapt(&file.to_string_lossy()).args(&paths).output().expect("runs");
        let files: Vec<String> = String::from_utf8(out.stdout).expect("UTF-8").lines().map(report).collect();
        assert_eq!(live, files, "{id}");
    }
    fs::remove_dir_all(&dir).expect("clean up");
}

/// Files are read one at a time, so a recording larger than a small node's memory still runs:
/// the first file's line is out before the second, which is missing, is opened.
#[test]
fn pidgin_adapt_reads_one_file_at_a_time() {
    let good = "fixtures/adapters/mavlink/in/v1-heading-west.bin";
    let out = Command::new(env!("CARGO_BIN_EXE_pidgin-adapt"))
        .args(["--adapter", "mavlink", "--registry", "spec/v0/examples/registry.fictional.json"])
        .args(["--context", CONTEXT, good, "missing.bin"])
        .current_dir(repo_root())
        .output()
        .expect("runs");
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("cannot read missing.bin: "));
    assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), 1);
}
