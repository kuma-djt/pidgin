//! Fuzzing with proptest (pure Rust). Nothing panics on any input, every quarantine has a
//! reason, and admitting the same bytes twice gives the same outcome.
//!
//! Raise the case count with PROPTEST_CASES (CI's fuzz job does).

mod common;

use std::sync::LazyLock;

use pidgin_core::{Declaration, MAX_RECORD_BYTES, Outcome, Registry, admit};
use proptest::prelude::*;
use serde_json::Value;

use common::{read, registry};

static REG: LazyLock<Registry> = LazyLock::new(registry);
static VALID: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_slice(&read("spec/v0/examples/envelope.valid.json")).unwrap());
static DECL: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_slice(&read("spec/v0/examples/declaration.ais.json")).unwrap());

fn check(bytes: &[u8]) {
    let first = admit(bytes, &REG);
    if let Outcome::Quarantined { reasons, .. } = &first {
        assert!(!reasons.is_empty(), "quarantine without a reason");
    }
    assert_eq!(first, admit(bytes, &REG), "same bytes, different outcome");
}

fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>().prop_filter("finite", |f| f.is_finite()).prop_map(Value::from),
        ".{0,12}".prop_map(Value::String),
        Just(serde_json::json!({"$unknown": true})),
        Just(serde_json::json!({"$unknown": false})),
    ];
    leaf.prop_recursive(5, 64, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::btree_map(".{0,8}", inner, 0..6).prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// Every JSON pointer into `v`.
fn pointers(v: &Value, here: String, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, child) in m {
                let p = format!("{here}/{}", k.replace('~', "~0").replace('/', "~1"));
                out.push(p.clone());
                pointers(child, p, out);
            }
        }
        Value::Array(a) => {
            for (i, child) in a.iter().enumerate() {
                let p = format!("{here}/{i}");
                out.push(p.clone());
                pointers(child, p, out);
            }
        }
        _ => {}
    }
}

/// Replace (or, with `None`, delete) the value at one pointer.
fn mutate(base: &Value, which: usize, replacement: Option<Value>) -> Value {
    let mut v = base.clone();
    let mut ptrs = Vec::new();
    pointers(&v, String::new(), &mut ptrs);
    let ptr = &ptrs[which % ptrs.len()];
    let (parent, last) = ptr.rsplit_once('/').unwrap();
    let last = last.replace("~1", "/").replace("~0", "~");
    match (v.pointer_mut(parent), replacement) {
        (Some(Value::Object(m)), Some(r)) => {
            m.insert(last, r);
        }
        (Some(Value::Object(m)), None) => {
            m.remove(&last);
        }
        (Some(Value::Array(a)), r) => {
            let i: usize = last.parse().unwrap();
            match r {
                Some(r) => a[i] = r,
                None => {
                    a.remove(i);
                }
            }
        }
        _ => {}
    }
    v
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..2048)) {
        check(&bytes);
    }

    #[test]
    fn arbitrary_json_never_panics(v in arb_json()) {
        check(&serde_json::to_vec(&v).unwrap());
    }

    #[test]
    fn mutated_valid_records_never_panic(which in any::<usize>(), r in prop::option::of(arb_json())) {
        check(&serde_json::to_vec(&mutate(&VALID, which, r)).unwrap());
    }

    #[test]
    fn mutated_records_with_byte_flips_never_panic(which in any::<usize>(), flips in prop::collection::vec((any::<usize>(), any::<u8>()), 1..8)) {
        let mut bytes = serde_json::to_vec(&mutate(&VALID, which, None)).unwrap();
        for (at, b) in flips {
            let i = at % bytes.len();
            bytes[i] = b;
        }
        check(&bytes);
    }

    #[test]
    fn mutated_declarations_never_panic(which in any::<usize>(), r in prop::option::of(arb_json())) {
        let bytes = serde_json::to_vec(&mutate(&DECL, which, r)).unwrap();
        if let Err(reasons) = Declaration::from_json(&bytes, &REG) {
            prop_assert!(!reasons.is_empty());
        }
    }
}

#[test]
fn oversized_input_is_quarantined_unparsed() {
    let big = vec![b' '; MAX_RECORD_BYTES + 1];
    let codes: Vec<_> = admit(&big, &REG).reasons().iter().map(|r| r.code.as_str()).collect();
    assert_eq!(codes, ["too_large"]);
}
