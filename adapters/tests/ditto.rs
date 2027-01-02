//! The Ditto egress, offline. The schemas of Ditto's own CoT library and the outside decoders
//! check the output in the `ditto` CI job.

mod common;

use pidgin_adapters::ditto::{self, Sent, Target, TimeUnits};
use pidgin_adapters::{Adapter, by_id, run, tak};
use pidgin_core::{Egress, Outcome, Tri};
use proptest::prelude::*;
use serde_json::json;

use common::{adapter_fixtures, context, read, registry};

fn target(time_units: TimeUnits) -> Target {
    Target {
        tak: tak::Target {
            stale_after_s: 60,
            msl_geoid: None,
            track_dimension: None,
            detection_dimension: None,
            detection_range_m: None,
            detection_fov_deg: None,
        },
        peer_key: "pidgin-test".into(),
        time_units,
    }
}

#[test]
fn every_record_ends_in_one_result_and_every_document_carries_its_record_and_marking() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let target = target(TimeUnits::Java);
    let mut sent = 0;
    for (id, path, _) in adapter_fixtures() {
        let a: &dyn Adapter = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        let src = read(&format!("fixtures/{path}"));
        let results = ditto::unit(a, &src, &context(), &reg, &egress, &target);
        let admitted = run(a, &src, &context(), &reg).outcomes;
        assert_eq!(results.len(), admitted.len(), "{path}: one result per record");
        assert_eq!(results, ditto::unit(a, &src, &context(), &reg, &egress, &target), "{path}: deterministic");
        for (r, outcome) in results.iter().zip(&admitted) {
            let Sent::Sent { record_id, event } = r else { continue };
            let Outcome::Accepted { envelope, .. } = outcome else { panic!("{path}: sent a quarantined record") };
            sent += 1;
            let doc = &event["document"];
            let record = &doc["r"]["__pidgin"];
            assert_eq!(record["record_id"], json!(record_id), "{path}");
            // The marking travels as the envelope holds it: never another level, never dropped.
            assert_eq!(record["marking"], json!(envelope.releasability), "{path}: {doc}");
            assert!(doc["j"].is_number() && doc["l"].is_number(), "{path}: position cut: {doc}");
            assert!(["track", "map_items", "generic"].contains(&event["collection"].as_str().unwrap_or("")), "{path}");
        }
    }
    assert!(sent > 0, "no fixture became a Ditto document");
}

#[test]
fn a_time_finer_than_tak_holds_is_kept_to_the_nanosecond() {
    let (reg, klv) = (registry(), by_id("klv").expect("klv"));
    let src = read("fixtures/adapters/klv/in/hovering.bin");
    let [Outcome::Accepted { envelope, .. }] = &run(klv, &src, &context(), &reg).outcomes[..] else { panic!("one") };
    let mut env = envelope.clone();
    let Tri::Present(t) = &mut env.time.observed_at else { panic!("observed") };
    t.ns = 123_456_789;
    let doc = ditto::document(&env, &target(TimeUnits::Java)).expect("written");
    let exact = &doc["document"]["r"]["__pidgin"]["exact_time"];
    assert_eq!(exact["time"], json!("2026-12-19T00:00:00.123456789Z"), "{doc}");
    assert_eq!(exact["stale"], json!("2026-12-19T00:01:00.123456789Z"), "{doc}");
}

#[test]
fn how_a_detection_is_drawn_is_carried() {
    let v: serde_json::Value =
        serde_json::from_slice(&read("fixtures/conformance/valid/detection-observation.json")).unwrap();
    let env = pidgin_core::Envelope::from_value(&v, &registry()).expect("valid");
    let doc = ditto::document(&env, &target(TimeUnits::Java)).expect("a circle at the range");
    let display = &doc["document"]["r"]["__pidgin"]["display"];
    assert_eq!((&display["length_m"], &display["length"]), (&json!("1500"), &json!("measured")), "{doc}");
}

#[test]
fn a_partner_the_marking_does_not_name_gets_no_ditto_document() {
    let reg = registry();
    let egress = Egress::new("SYL", "RURITANIA", &reg).expect("SYL is a fictional partner");
    for (id, path, _) in adapter_fixtures() {
        let a = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        for r in
            ditto::unit(a, &read(&format!("fixtures/{path}")), &context(), &reg, &egress, &target(TimeUnits::Schema))
        {
            assert!(matches!(r, Sent::Held { .. } | Sent::Quarantined { .. }), "{path}: {r:?}");
        }
    }
}

/// One CoT event of `cot_type` with `detail` as its <detail>, through the Ditto egress.
fn cot(cot_type: &str, detail: &str, units: TimeUnits) -> Vec<Sent> {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let src = format!(
        "<event version='2.0' uid='U1' type='{cot_type}' time='2026-12-16T00:03:00.0005Z' start='2026-12-16T00:03:00Z' \
         stale='2026-12-16T00:08:00Z' how='m-g'><point lat='46' lon='-0.5' hae='15' ce='1' le='2'/>{detail}</event>"
    );
    let a: &dyn Adapter = by_id("cot").expect("cot adapter");
    ditto::unit(a, src.as_bytes(), &context(), &reg, &egress, &target(units))
}

/// The one document `cot` sends: its collection and document.
fn one(cot_type: &str, detail: &str, units: TimeUnits) -> serde_json::Value {
    match cot(cot_type, detail, units).as_slice() {
        [Sent::Sent { event, .. }] => event.clone(),
        other => panic!("one document sent: {other:?}"),
    }
}

#[test]
fn a_cot_event_becomes_the_document_ditto_cot_describes() {
    let detail = "<detail><contact callsign='ALPHA 1'/><track course='90' speed='4.5'/><remarks>hi</remarks></detail>";
    let event = one("a-f-G-U-C", detail, TimeUnits::Java);
    assert_eq!(event["collection"], "track");
    let doc = &event["document"];
    for (key, want) in [
        ("_id", json!("U1")),
        ("d", json!("U1")),
        ("_v", json!(2)),
        ("a", json!("pidgin-test")),
        ("e", json!("ALPHA 1")),
        ("c", json!("ALPHA 1")),
        ("w", json!("a-f-G-U-C")),
        ("p", json!("m-g")),
        ("j", json!(46.0)),
        ("l", json!(-0.5)),
        ("i", json!(15.0)),
        ("h", json!(1.0)),
        ("k", json!(2.0)),
        // Java reader: time in milliseconds, start and stale in microseconds.
        ("b", json!(1_797_379_380_000_u64)),
        ("n", json!(1_797_379_380_000_000_u64)),
        ("o", json!(1_797_379_680_000_000_u64)),
    ] {
        assert_eq!(doc[key], want, "{key} in {doc}");
    }
    assert_eq!(doc["r"]["track"], json!({"course": "90", "speed": "4.5"}));
    assert_eq!(doc["r"]["remarks"], json!("hi"));
    // The half millisecond b cannot hold is kept in full.
    assert_eq!(doc["r"]["__pidgin"]["exact_time"], json!({"time": "2026-12-16T00:03:00.0005Z"}));

    let rust = &one("a-f-G-U-C", detail, TimeUnits::Rust)["document"];
    assert_eq!(rust["b"], json!(1_797_379_380_000_500_u64), "{rust}");
    assert_eq!(rust["r"]["__pidgin"].get("exact_time"), None);
    let schema = &one("a-f-G-U-C", detail, TimeUnits::Schema)["document"];
    assert_eq!(schema["n"], json!(1_797_379_380_000_u64));
}

#[test]
fn collections_follow_ditto_cot() {
    assert_eq!(one("a-f-G-U-C", "", TimeUnits::Java)["collection"], "track");
    assert_eq!(one("a-f-X", "", TimeUnits::Java)["collection"], "map_items");
    assert_eq!(one("t-s", "", TimeUnits::Java)["collection"], "generic");
    for chat in ["b-t-f", "b-f-t-f", "t-x-c-t"] {
        assert!(matches!(cot(chat, "", TimeUnits::Java).as_slice(), [Sent::Refused { .. }]), "{chat}");
    }
}

#[test]
fn detail_the_ditto_map_cannot_hold_whole_is_refused_never_cut() {
    for detail in [
        "<detail><link uid='a'/><link uid='b'/></detail>",
        "<detail><remarks> padded </remarks></detail>",
        "<detail><a>text<b/></a></detail>",
        "<detail label='important'><remarks>hi</remarks></detail>",
        "<detail>message<remarks>hi</remarks></detail>",
    ] {
        let results = cot("a-f-G", detail, TimeUnits::Java);
        let [Sent::Refused { reasons, .. }] = results.as_slice() else { panic!("{detail}: {results:?}") };
        assert!(reasons[0].path.starts_with("/event/detail"), "{detail}: {reasons:?}");
    }
}

proptest! {
    #[test]
    fn any_detail_ends_in_one_result(detail in "<detail>[<>a-c/='\" &;x!\\[\\]-]{0,40}</detail>") {
        prop_assert_eq!(cot("a-f-G", &detail, TimeUnits::Java).len(), 1);
    }
}
