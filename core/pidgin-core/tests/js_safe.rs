//! Every number in an envelope survives a consumer that reads JSON numbers as IEEE doubles
//! (JavaScript's `JSON.parse` / `JSON.stringify`, and many other JSON libraries).

mod common;

use pidgin_core::{Egress, Envelope, Instant, MAX_SAFE_INTEGER, Outcome, Release, admit, canonical_json, release};
use proptest::prelude::*;
use serde_json::{Number, Value};

use common::{files_under, read, registry, repo_root};

/// What a double-based reader does to a JSON value: every number becomes an f64, and
/// integral values print back without a fraction, as `JSON.stringify` does.
fn through_doubles(v: &Value) -> Value {
    match v {
        Value::Number(n) => {
            let d = n.as_f64().expect("JSON numbers are finite");
            if d.fract() == 0.0 && d.abs() <= MAX_SAFE_INTEGER as f64 {
                Value::from(d as i64)
            } else {
                Value::Number(Number::from_f64(d).expect("finite"))
            }
        }
        Value::Array(a) => Value::Array(a.iter().map(through_doubles).collect()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), through_doubles(v))).collect()),
        other => other.clone(),
    }
}

/// Envelope -> JSON -> double-based reader -> JSON -> admit gives the same envelope and the
/// same canonical bytes.
fn assert_js_round_trip(env: &Envelope) {
    let reg = registry();
    let once = canonical_json(&Outcome::Accepted { input_sha256: String::new(), envelope: Box::new(env.clone()) })
        .expect("serializes");
    let js = serde_json::to_vec(&through_doubles(&serde_json::to_value(env).expect("serializes"))).expect("bytes");
    let Outcome::Accepted { envelope: back, .. } = admit(&js, &reg) else {
        panic!("a JS-rewritten envelope must still be accepted: {:?}", admit(&js, &reg).reasons());
    };
    assert_eq!(&*back, env, "values changed through a double-based reader");
    let twice = canonical_json(&Outcome::Accepted { input_sha256: String::new(), envelope: back }).expect("serializes");
    assert_eq!(once, twice, "canonical bytes changed through a double-based reader");
}

fn accepted(path: &str) -> Envelope {
    match admit(&read(path), &registry()) {
        Outcome::Accepted { envelope, .. } => *envelope,
        other => panic!("{path} must be accepted: {:?}", other.reasons()),
    }
}

/// Every envelope Pidgin hands out: each valid fixture and the spec example, each envelope in
/// an adapter's expected report, and each of those released toward each partner.
#[test]
fn every_emitted_envelope_survives_a_double_based_reader() {
    let root = repo_root();
    let mut admitted: Vec<Envelope> = files_under(&root, &root.join("fixtures/conformance/valid"))
        .iter()
        .chain(&["spec/v0/examples/envelope.valid.json".to_owned()])
        .map(|rel| accepted(rel))
        .collect();
    for rel in files_under(&root, &root.join("fixtures/adapters")) {
        if rel.contains("/expected/") {
            let report: Value = serde_json::from_slice(&read(&rel)).expect("report is JSON");
            for o in report["outcomes"].as_array().expect("outcomes") {
                if o["outcome"] == "accepted" {
                    let bytes = serde_json::to_vec(&o["envelope"]).expect("serializes");
                    let Outcome::Accepted { envelope, .. } = admit(&bytes, &registry()) else { panic!("{rel}") };
                    admitted.push(*envelope);
                }
            }
        }
    }
    let reg = registry();
    let mut released = vec![];
    for (partner, scheme) in [("RUR", "RURITANIA"), ("SYL", "SYLDAVIA")] {
        let egress = Egress::new(partner, scheme, &reg).expect("example registry has the table");
        for env in &admitted {
            if let Release::Released { envelope, .. } = release(env, &reg, &egress) {
                released.push(*envelope);
            }
        }
    }
    admitted.extend(released);
    for env in &admitted {
        assert_js_round_trip(env);
    }
    // Pinned so a loader that silently finds nothing in one category fails here.
    assert_eq!(admitted.len(), 169, "valid fixtures and example, adapter outputs, and their releases");
}

#[test]
fn nanosecond_precision_survives_where_a_single_integer_would_not() {
    // The 0.1.0 encoding: one integer of nanoseconds. A double cannot hold it exactly.
    let ns: u64 = 1_797_379_200_123_456_789;
    assert_ne!(ns as f64 as u64, ns, "the old encoding loses precision; this test guards the reason for 0.2.0");

    let mut env = accepted("spec/v0/examples/envelope.valid.json");
    let t = Instant::from_total_ns(u128::from(ns)).expect("in range");
    assert_eq!((t.s, t.ns), (1_797_379_200, 123_456_789));
    env.time.observed_at = pidgin_core::Tri::Present(t);
    assert_js_round_trip(&env);
}

#[test]
fn integers_above_two_to_the_53_are_quarantined() {
    let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/envelope.valid.json")).unwrap();
    v["time"]["observed_at"]["s"] = Value::from(MAX_SAFE_INTEGER + 1);
    v["mapping"]["version"] = Value::from(MAX_SAFE_INTEGER + 1);
    let outcome = admit(&serde_json::to_vec(&v).unwrap(), &registry());
    let paths: Vec<(&str, &str)> = outcome.reasons().iter().map(|r| (r.path.as_str(), r.code.as_str())).collect();
    assert_eq!(paths, [("/mapping/version", "out_of_range"), ("/time/observed_at/s", "out_of_range")]);

    v["mapping"]["version"] = Value::from(1);
    v["time"]["observed_at"] = serde_json::json!({"s": 1, "ns": 1_000_000_000});
    let codes: Vec<_> =
        admit(&serde_json::to_vec(&v).unwrap(), &registry()).reasons().iter().map(|r| r.code.as_str()).collect();
    assert_eq!(codes, ["out_of_range"]);
}

proptest! {
    #[test]
    fn any_instant_in_range_round_trips_exactly(s in 0..=MAX_SAFE_INTEGER, ns in 0u32..Instant::NS_PER_S) {
        let t = Instant::new(s, ns).expect("in range");
        prop_assert_eq!(Instant::from_total_ns(t.total_ns()), Some(t));
        let mut env = accepted("spec/v0/examples/envelope.valid.json");
        env.time.received_at = pidgin_core::Tri::Present(t);
        assert_js_round_trip(&env);
    }
}

proptest! {
    /// Extensions carry source values as they are, but not an integer a double reader would
    /// round: at any depth, it is accepted exactly when its magnitude is at most 2^53 - 1, and
    /// an accepted one survives a double-based reader.
    #[test]
    fn extension_integers_follow_the_2_53_rule_at_any_depth(
        n in prop_oneof![
            any::<i64>(),
            -(MAX_SAFE_INTEGER as i64) - 2..=-(MAX_SAFE_INTEGER as i64) + 2,
            (MAX_SAFE_INTEGER as i64) - 2..=(MAX_SAFE_INTEGER as i64) + 2,
        ],
        depth in 0usize..4,
    ) {
        let mut value = Value::from(n);
        for d in 0..depth {
            value = if d % 2 == 0 { Value::Array(vec![value]) } else { serde_json::json!({"k": value}) };
        }
        let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/envelope.valid.json")).unwrap();
        v["payload"]["extensions"]["/n"] = value;
        let outcome = admit(&serde_json::to_vec(&v).unwrap(), &registry());
        let safe = n.unsigned_abs() <= MAX_SAFE_INTEGER;
        match &outcome {
            Outcome::Accepted { envelope, .. } => {
                prop_assert!(safe, "{} accepted", n);
                assert_js_round_trip(envelope);
            }
            Outcome::Quarantined { reasons, .. } => {
                prop_assert!(!safe, "{} quarantined: {:?}", n, reasons);
                prop_assert!(reasons.iter().all(|r| r.code.as_str() == "out_of_range"
                    && r.path.starts_with("/payload/extensions/~1n")), "{:?}", reasons);
            }
        }
    }
}
