//! Nothing panics on any input, every quarantine has a reason, and running the same bytes
//! twice gives the same report, for every adapter. Raise the case count with PROPTEST_CASES.

mod common;

use std::sync::LazyLock;

use pidgin_adapters::learn::{Operator, Recorded, learn};
use pidgin_adapters::mapped::Mapped;
use pidgin_adapters::{Context, Report, all, run};
use pidgin_core::{Instant, Outcome, Registry};
use proptest::prelude::*;
use serde_json::{Value, json};

use common::{adapter_fixtures, context, read, registry};

static REG: LazyLock<Registry> = LazyLock::new(registry);
static CTX: LazyLock<Context> = LazyLock::new(context);
/// Every adapter fixture's bytes, as seeds for mutation.
static SEEDS: LazyLock<Vec<Vec<u8>>> =
    LazyLock::new(|| adapter_fixtures().iter().map(|(_, p, _)| read(&format!("fixtures/{p}"))).collect());

fn check(bytes: &[u8]) {
    for a in all() {
        let first: Report = run(*a, bytes, &CTX, &REG);
        for o in &first.outcomes {
            if let Outcome::Quarantined { reasons, .. } = o {
                assert!(!reasons.is_empty(), "{}: quarantine without a reason", a.id());
            }
        }
        assert!(!first.outcomes.is_empty() || first.round_trip.is_some(), "{}: no outcome at all", a.id());
        assert_eq!(first, run(*a, bytes, &CTX, &REG), "{}: same bytes, different report", a.id());
    }
}

#[derive(Debug, Clone)]
enum Edit {
    Flip(usize, u8),
    Insert(usize, u8),
    Delete(usize),
    Truncate(usize),
}

fn apply(mut b: Vec<u8>, edits: &[Edit]) -> Vec<u8> {
    for e in edits {
        let n = b.len().max(1);
        match *e {
            Edit::Flip(i, x) if !b.is_empty() => b[i % n] ^= x,
            Edit::Insert(i, x) => b.insert(i % (b.len() + 1), x),
            Edit::Delete(i) if !b.is_empty() => {
                b.remove(i % n);
            }
            Edit::Truncate(i) => b.truncate(i % (b.len() + 1)),
            _ => {}
        }
    }
    b
}

fn arb_edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        (any::<usize>(), 1u8..=255).prop_map(|(i, x)| Edit::Flip(i, x)),
        (any::<usize>(), any::<u8>()).prop_map(|(i, x)| Edit::Insert(i, x)),
        any::<usize>().prop_map(Edit::Delete),
        any::<usize>().prop_map(Edit::Truncate),
    ]
}

/// A number a feed might hold, or might only hold when it is broken.
fn arb_number() -> impl Strategy<Value = Value> {
    prop_oneof![
        (-2e9f64..2e9).prop_map(Value::from),
        (-90.0f64..90.0).prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        Just(Value::from(0)),
    ]
}

proptest! {
    /// The example mapping on messages of its own shape, whatever their numbers: a record or a
    /// reason, and never a position off the globe.
    #[test]
    fn a_mapping_never_panics_on_its_own_shape(numbers in prop::collection::vec(arb_number(), 9)) {
        let mapped = Mapped::from_json(&read("examples/unseen-feed/mapping.json"), &REG).expect("loads");
        let mut message = json!({"msg": "STATE", "mode": "AUTO"});
        for (k, v) in ["unit", "up_ms", "lat", "lon", "alt", "vn", "ve", "vu", "battery"].iter().zip(numbers) {
            message[*k] = if *k == "unit" { json!(7) } else if v.is_number() { v } else { json!(1) };
        }
        let report = run(&mapped, message.to_string().as_bytes(), &CTX, &REG);
        prop_assert_eq!(report.outcomes.len(), 1);
        if let Outcome::Quarantined { reasons, .. } = &report.outcomes[0] {
            prop_assert!(!reasons.is_empty());
            prop_assert!(!reasons[0].detail.contains("not the shape"), "{:?}", reasons);
        }
    }

    /// The loop on a feed of junk: it ends, never panics, and finds nothing in it.
    #[test]
    fn junk_proves_nothing(
        rows in prop::collection::vec((prop::collection::vec(arb_number(), 4), 0u64..40), 0..60),
        start in 0u64..=253_402_300_000,
    ) {
        let mut s = start;
        let recording: Vec<Recorded> = rows.into_iter().filter_map(|(row, wait)| {
            s += wait;
            let message = json!({"a": row[0], "b": row[1], "c": [row[2], row[3]]});
            Some(Recorded { received_at: Instant::new(s, 0)?, message })
        }).collect();
        let op = Operator { name: "junk", tracks: "space", context: &CTX, id: None, leave_out: Default::default() };
        let learned = learn(&recording, &op, &REG);
        prop_assert!(learned.mapping.is_none(), "{}", learned.report);
    }

    #[test]
    fn arbitrary_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        check(&bytes);
    }

    #[test]
    fn mutated_fixtures_never_panic(seed in any::<prop::sample::Index>(), edits in prop::collection::vec(arb_edit(), 1..6)) {
        let base = seed.get(&SEEDS).clone();
        check(&apply(base, &edits));
    }
}
