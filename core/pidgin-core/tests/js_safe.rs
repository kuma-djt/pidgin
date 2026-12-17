//! Every number in an envelope survives a consumer that reads JSON numbers as IEEE doubles
//! (JavaScript's `JSON.parse` / `JSON.stringify`, and many other JSON libraries).

mod common;

use pidgin_core::{Envelope, Instant, MAX_SAFE_INTEGER, Outcome, admit, canonical_json};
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

#[test]
fn every_valid_envelope_survives_a_double_based_reader() {
    let root = repo_root();
    let mut checked = 0;
    for rel in files_under(&root, &root.join("fixtures/conformance/valid")) {
        assert_js_round_trip(&accepted(&rel));
        checked += 1;
    }
    assert_js_round_trip(&accepted("spec/v0/examples/envelope.valid.json"));
    assert!(checked > 0);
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
