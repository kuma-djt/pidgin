//! The ZMeta egress, offline. ZMeta's own validator and the outside decoders check the output
//! in the `zmeta` CI job.

mod common;

use pidgin_adapters::zmeta::{self, EXTENSION, Sent, Target};
use pidgin_adapters::{Adapter, by_id, run};
use pidgin_core::{Egress, Outcome};
use serde_json::{Value, json};

use common::{adapter_fixtures, context, read, registry};

fn target() -> Target {
    Target { producer: "packet-analyzer-pidgin".into(), platform_id: "pidgin-test".into() }
}

#[test]
fn every_record_ends_in_one_result_and_every_event_carries_its_record_and_marking() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let mut sent = 0;
    for (id, path, _) in adapter_fixtures() {
        let a: &dyn Adapter = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        let src = read(&format!("fixtures/{path}"));
        let results = zmeta::unit(a, &src, &context(), &reg, &egress, &target());
        let admitted = run(a, &src, &context(), &reg).outcomes;
        assert_eq!(results.len(), admitted.len(), "{path}: one result per record");
        assert_eq!(results, zmeta::unit(a, &src, &context(), &reg, &egress, &target()), "{path}: deterministic");
        for (r, outcome) in results.iter().zip(&admitted) {
            let Sent::Sent { record_id, event } = r else { continue };
            let Outcome::Accepted { envelope, .. } = outcome else { panic!("{path}: sent a quarantined record") };
            sent += 1;
            // A classified detection is its observation, then one inference per class.
            let events = event.as_array().cloned().unwrap_or_else(|| vec![event.clone()]);
            let event = &events[0];
            assert_eq!(event["event"]["event_id"], json!(record_id), "{path}");
            // The marking travels as the envelope holds it: never another level, never dropped.
            for e in &events {
                assert_eq!(
                    e["payload"]["extensions"][EXTENSION]["marking"],
                    json!(envelope.releasability),
                    "{path}: {e}"
                );
            }
            let geo = &event["payload"]["geo"];
            assert!(geo["lat"].is_number() && geo["lon"].is_number(), "{path}: position cut: {event}");
            // Only an altitude above the ellipsoid is canonical (ZMeta contract 6.2); a position
            // without one is the declared 2-D form, which only v1.1.0 has. A detection is always
            // v1.1.0, so it may carry `alt_m` there too.
            match (geo.get("alt_m"), event["zmeta_version"].as_str()) {
                (Some(_), Some("1.0" | "1.1.0")) => assert_eq!(geo.get("dimensionality"), None, "{path}"),
                (None, Some("1.1.0")) => assert_eq!(geo["dimensionality"], "2D", "{path}"),
                other => panic!("{path}: altitude and lane disagree: {other:?} in {event}"),
            }
        }
    }
    assert!(sent > 0, "no fixture became a ZMeta event");
}

#[test]
fn a_partner_the_marking_does_not_name_gets_no_zmeta_event() {
    let reg = registry();
    let egress = Egress::new("SYL", "RURITANIA", &reg).expect("SYL is a fictional partner");
    for (id, path, _) in adapter_fixtures() {
        let a = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        for r in zmeta::unit(a, &read(&format!("fixtures/{path}")), &context(), &reg, &egress, &target()) {
            assert!(matches!(r, Sent::Held { .. } | Sent::Quarantined { .. }), "{path}: {r:?}");
        }
    }
}

/// Detections of each kind ZMeta holds, made from the conformance example, into ZMeta events,
/// kept in `fixtures/zmeta/detections.jsonl`. The `zmeta` CI job runs ZMeta's own validator on
/// that file, so the RF, acoustic and classification forms are checked by ZMeta before any feed
/// that makes them exists.
#[test]
fn detections_become_zmeta_observations_and_classifications() {
    let reg = registry();
    let base: Value = serde_json::from_slice(&read("fixtures/conformance/valid/detection-observation.json")).unwrap();
    let true_bearing =
        json!({"azimuth_deg": 135.0, "reference": "true", "error": {"value_deg": 3.0, "metric": "1_sigma"}});
    let cases = [
        // A bearing relative to the array with no heading, no bandwidth: kept in features, and
        // ZMeta's 0.
        ("rf-relative-bearing-no-bandwidth", json!({"detection": {"sensor": {"heading": null}}})),
        ("rf-true-bearing", json!({"detection": {"bearing": true_bearing, "signal": {"bandwidth_hz": 2.0e7}}})),
        (
            "acoustic-configured-sensor",
            json!({"detection": {"modality": "acoustic", "bearing": null, "range": null,
                   "signal": {"center_freq_hz": 187.5, "bandwidth_hz": null, "level": {"value_db": 45.0, "reference": "dBFS"}}}}),
        ),
        (
            "eo-located",
            json!({"space": {"datum": "WGS84", "position": {"lat_deg": 21.31, "lon_deg": -157.89},
                             "altitude": {"value_m": 40.0, "reference": "HAE"}},
                   "detection": {"modality": "eo", "bearing": null, "range": null, "signal": null}}),
        ),
        ("radar", json!({"detection": {"modality": "radar"}})),
        ("rf-no-level", json!({"detection": {"signal": {"level": null}}})),
        // A bearing relative to the array, turned to true by the sensor's true heading; the
        // measured angle stays in features.
        ("rf-turned-by-heading", json!({})),
    ];
    let mut out = String::new();
    for (n, (name, patch)) in cases.into_iter().enumerate() {
        let mut v = base.clone();
        merge(&mut v, &patch);
        // One record ID per case, as ZMeta reads one event ID as one event.
        v["record_id"] = json!(format!("01937f2a-5c3e-7a10-8b2c-3d4e5f6071a{n}"));
        let env = pidgin_core::Envelope::from_value(&v, &reg).unwrap_or_else(|r| panic!("{name}: {r:?}"));
        let line = match zmeta::event(&env, &target()) {
            Ok(events) => {
                let all = events.as_array().cloned().unwrap_or_else(|| vec![events.clone()]);
                assert_eq!(all[0]["event"]["event_id"], json!(env.record_id), "{name}");
                for e in &all[1..] {
                    assert_eq!(e["lineage"]["based_on"], json!([env.record_id]), "{name}");
                    assert_ne!(e["event"]["event_id"], json!(env.record_id), "{name}");
                }
                json!({"case": name, "events": all})
            }
            Err(r) => json!({"case": name, "refused": r}),
        };
        out.push_str(&format!("{line}\n"));
    }
    common::golden("fixtures/zmeta/detections.jsonl", out.as_bytes());

    // A class whose confidence the source marked unknown: no classification, and named unknown,
    // never absent.
    let mut v = base.clone();
    merge(
        &mut v,
        &json!({"detection": {"classes": [{"label": "UAV", "taxonomy": "BSI Flex 335 v2.0",
                                                     "confidence": {"$unknown": true}}]}}),
    );
    let env = pidgin_core::Envelope::from_value(&v, &reg).expect("valid");
    let event = zmeta::event(&env, &target()).expect("sent");
    let record = &event["payload"]["extensions"][zmeta::EXTENSION];
    assert!(event.is_object(), "no classification without a confidence: {event}");
    assert!(record["unknown"].as_array().unwrap().contains(&json!("/detection/classes/0/confidence")), "{record}");
    assert!(!record["absent"].as_array().into_iter().flatten().any(|p| p == "/detection/classes/0/confidence"));
}

/// `patch` over `v`: objects merge, `null` deletes, anything else replaces.
fn merge(v: &mut Value, patch: &Value) {
    match (v, patch) {
        (Value::Object(o), Value::Object(p)) => {
            for (k, pv) in p {
                if pv.is_null() {
                    o.remove(k);
                } else {
                    merge(o.entry(k.clone()).or_insert(Value::Null), pv);
                }
            }
        }
        (v, p) => *v = p.clone(),
    }
}
