//! Nothing panics on any input, every quarantine has a reason, and running the same bytes
//! twice gives the same report, for every adapter. Raise the case count with PROPTEST_CASES.

mod common;

use std::sync::LazyLock;

use pidgin_adapters::{Context, Report, all, run};
use pidgin_core::Registry;
use proptest::prelude::*;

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
            if let pidgin_core::Outcome::Quarantined { reasons, .. } = o {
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

proptest! {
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
