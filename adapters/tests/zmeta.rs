//! The ZMeta egress, offline. ZMeta's own validator and the outside decoders check the output
//! in the `zmeta` CI job.

mod common;

use pidgin_adapters::zmeta::{self, EXTENSION, Sent, Target};
use pidgin_adapters::{Adapter, by_id, run};
use pidgin_core::{Egress, Outcome};
use serde_json::json;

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
            assert_eq!(event["event"]["event_id"], json!(record_id), "{path}");
            let record = &event["payload"]["extensions"][EXTENSION];
            // The marking travels as the envelope holds it: never another level, never dropped.
            assert_eq!(record["marking"], json!(envelope.releasability), "{path}: {event}");
            let geo = &event["payload"]["geo"];
            assert!(geo["lat"].is_number() && geo["lon"].is_number(), "{path}: position cut: {event}");
            // Only an altitude above the ellipsoid is canonical (ZMeta contract 6.2).
            match (geo.get("alt_m"), event["zmeta_version"].as_str()) {
                (Some(_), Some("1.0")) => assert_eq!(geo.get("dimensionality"), None, "{path}"),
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
