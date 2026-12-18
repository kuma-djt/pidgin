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

/// CI's fuzz job claims a case count per property. Proptest falls back to 256 when
/// PROPTEST_CASES does not parse, so check the count it actually runs.
#[test]
fn fuzz_runs_the_case_count_ci_claims() {
    if let Ok(claimed) = std::env::var("PIDGIN_FUZZ_CASES") {
        assert_eq!(ProptestConfig::default().cases.to_string(), claimed);
    }
}

#[test]
fn oversized_input_is_quarantined_unparsed() {
    let big = vec![b' '; MAX_RECORD_BYTES + 1];
    let codes: Vec<_> = admit(&big, &REG).reasons().iter().map(|r| r.code.as_str()).collect();
    assert_eq!(codes, ["too_large"]);
}

// ---------------------------------------------------------------------------------------------
// The releasability rule engine. An independent oracle restates the rules from the spec; the
// engine must agree with it. Agreement over every case means no decision comes from a default.

mod engine {
    use std::collections::BTreeSet;

    use pidgin_core::envelope::Marking;
    use pidgin_core::{Egress, Envelope, Outcome, Registry, Release, admit, release};
    use proptest::prelude::*;
    use serde_json::{Value, json};

    use super::{REG, VALID};

    /// What the spec says one marking becomes toward `partner` in `scheme`, or `None` to hold.
    fn oracle(m: &Marking, partner: &str, scheme: &str, reg: &Registry) -> Option<Marking> {
        let rel_to = m.rel_to.as_ref()?;
        if !rel_to.iter().any(|c| c == partner) {
            return None;
        }
        if m.scheme == scheme {
            return Some(m.clone());
        }
        let eq = reg.equivalences.iter().find(|e| e.from_scheme == m.scheme && e.to_scheme == scheme)?;
        let entry =
            |pairs: &[pidgin_core::registry::Pair], v: &str| pairs.iter().find(|p| p.from == v).map(|p| p.to.clone());
        let level = entry(&eq.levels, &m.level)?;
        let dissem = match &m.dissem {
            None => None,
            Some(d) => Some(d.iter().map(|c| entry(&eq.dissem, c)).collect::<Option<Vec<_>>>()?),
        };
        let target = reg.schemes.iter().find(|s| s.id == scheme)?;
        if !rel_to.iter().all(|c| target.rel_to_codes.contains(c)) {
            return None;
        }
        Some(Marking {
            scheme: scheme.to_owned(),
            level,
            dissem,
            rel_to: m.rel_to.clone(),
            originator: m.originator.clone(),
        })
    }

    fn subsets(items: &[String]) -> Vec<Vec<String>> {
        (0..1u32 << items.len())
            .map(|mask| {
                items.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, s)| s.clone()).collect()
            })
            .collect()
    }

    fn admitted(v: &Value, reg: &Registry) -> Option<Envelope> {
        match admit(&serde_json::to_vec(v).unwrap(), reg) {
            Outcome::Accepted { envelope, .. } => Some(*envelope),
            Outcome::Quarantined { .. } => None,
        }
    }

    /// Every record marking the fictional schemes allow, toward every partner in every scheme,
    /// with and without the signed table: about 4,500 cases. The engine must match the oracle
    /// on every one, and every rule must be reached.
    #[test]
    fn record_markings_match_the_oracle_exhaustively() {
        let with_table = REG.clone();
        let mut without = REG.clone();
        without.equivalences.clear();
        let mut codes_seen = BTreeSet::new();
        let (mut released, mut cases) = (0, 0);
        for reg in [&with_table, &without] {
            for scheme in &reg.schemes {
                for level in &scheme.levels {
                    for dissem in subsets(&scheme.dissem_controls) {
                        let rel_tos = subsets(&scheme.rel_to_codes).into_iter().map(Some).chain([None]);
                        for rel_to in rel_tos {
                            let mut v = VALID.clone();
                            v.as_object_mut().unwrap().remove("field_markings");
                            v["releasability"] = json!({"scheme": scheme.id, "level": level, "dissem": dissem});
                            if let Some(r) = &rel_to {
                                v["releasability"]["rel_to"] = json!(r);
                            }
                            let env = admitted(&v, reg).expect("every registry-valid marking is admitted");
                            for target in &reg.schemes {
                                for partner in &target.rel_to_codes {
                                    cases += 1;
                                    let eg = Egress::new(partner, &target.id, reg).unwrap();
                                    let want = oracle(&env.releasability, partner, &target.id, reg);
                                    match (release(&env, reg, &eg), want) {
                                        (Release::Released { envelope, held }, Some(m)) => {
                                            assert!(held.is_empty());
                                            assert_eq!(envelope.releasability, m);
                                            released += 1;
                                        }
                                        (Release::Held { reasons }, None) => {
                                            assert!(!reasons.is_empty());
                                            codes_seen.extend(reasons.iter().map(|r| r.code.as_str()));
                                        }
                                        (got, want) => panic!(
                                            "{:?} toward {partner} in {}: engine {got:?}, oracle {want:?}",
                                            env.releasability, target.id
                                        ),
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!((cases, released), (4564, 1184), "{cases} cases, {released} released");
        let rules = ["equivalence_missing", "marking_not_representable", "rel_to_excludes_partner"];
        assert_eq!(codes_seen, rules.into_iter().collect(), "every hold rule is reached, and nothing else");
    }

    const POINTERS: &[&str] = &[
        "/space",
        "/space/position",
        "/space/position/lat_deg",
        "/time/observed_at",
        "/uncertainty/cep_m",
        "/identity/crosswalk/0",
    ];

    /// A random signed table from Ruritania to Syldavia, or none.
    fn arb_registry() -> impl Strategy<Value = Registry> {
        let levels = prop::collection::vec(prop::option::of(0usize..3), 4);
        let controls = prop::collection::vec(prop::option::of(Just(0usize)), 2);
        (any::<bool>(), levels, controls).prop_map(|(present, levels, controls)| {
            let mut v: Value = serde_json::to_value(&*REG).unwrap();
            let rur = ["OPEN", "GUARDED", "SEALED", "CROWN"];
            let syl = ["PUBLIC", "RESTRICTED", "SECRET"];
            let level_pairs: Vec<Value> = levels
                .iter()
                .enumerate()
                .filter_map(|(i, to)| to.map(|t| json!({"from": rur[i], "to": syl[t]})))
                .collect();
            let control_pairs: Vec<Value> = ["NO-PRESS", "PALACE-ONLY"]
                .iter()
                .zip(&controls)
                .filter_map(|(from, to)| to.map(|_| json!({"from": from, "to": "NO-EXPORT"})))
                .collect();
            v["equivalences"] = if present {
                json!([{"id": "fuzz", "version": 1, "from_scheme": "RURITANIA", "to_scheme": "SYLDAVIA",
                        "signed_by": "Fuzz Board", "levels": level_pairs, "dissem": control_pairs}])
            } else {
                json!([])
            };
            Registry::from_json(&serde_json::to_vec(&v).unwrap()).expect("generated registry is valid")
        })
    }

    /// A Ruritanian marking, as (level index, controls, REL TO codes or none).
    fn arb_marking() -> impl Strategy<Value = (usize, Vec<bool>, Option<Vec<bool>>)> {
        (0usize..4, prop::collection::vec(any::<bool>(), 2), prop::option::of(prop::collection::vec(any::<bool>(), 4)))
    }

    fn pick(items: &[&str], mask: &[bool]) -> Vec<String> {
        items.iter().zip(mask).filter(|(_, on)| **on).map(|(s, _)| (*s).to_owned()).collect()
    }

    proptest! {
        /// Random tables, random record and field markings (kept under the record's high-water
        /// mark so the boundary admits them), random egress. Every field is released only as the
        /// oracle says, and nothing disappears without a reason.
        #[test]
        fn fields_match_the_oracle_and_nothing_vanishes(
            reg in arb_registry(),
            record in arb_marking(),
            fields in prop::collection::vec((0usize..POINTERS.len(), arb_marking()), 1..3),
            partner in 0usize..4,
            to_syldavia in any::<bool>(),
        ) {
            let levels = ["OPEN", "GUARDED", "SEALED", "CROWN"];
            let controls = ["NO-PRESS", "PALACE-ONLY"];
            let codes = ["RUR", "SYL", "GRS", "LEAGUE"];
            let (rl, rd, rr) = &record;
            let record_rel = rr.as_ref().map(|m| pick(&codes, m));
            let record_dissem = pick(&controls, rd);
            let mut v = VALID.clone();
            v["releasability"] = json!({"scheme": "RURITANIA", "level": levels[*rl], "dissem": record_dissem});
            if let Some(r) = &record_rel {
                v["releasability"]["rel_to"] = json!(r);
            }
            let mut fm = serde_json::Map::new();
            for (p, (fl, fd, fr)) in &fields {
                // Under the high-water mark: level no higher, controls a subset, REL TO a superset.
                let dissem: Vec<String> = pick(&controls, fd).into_iter().filter(|c| record_dissem.contains(c)).collect();
                let mut m = json!({"scheme": "RURITANIA", "level": levels[(*fl).min(*rl)], "dissem": dissem});
                let mut rel: Vec<String> = fr.as_ref().map(|m| pick(&codes, m)).unwrap_or_default();
                for c in record_rel.iter().flatten() {
                    if !rel.contains(c) { rel.push(c.clone()); }
                }
                if record_rel.is_some() || fr.is_some() {
                    m["rel_to"] = json!(rel);
                }
                fm.insert(POINTERS[*p].to_owned(), m);
            }
            v["field_markings"] = Value::Object(fm);
            let env = admitted(&v, &reg).expect("generated record is admitted");

            let (scheme, partner) = if to_syldavia { ("SYLDAVIA", ["RUR", "SYL", "BRD"][partner % 3]) } else { ("RURITANIA", codes[partner]) };
            let eg = Egress::new(partner, scheme, &reg).unwrap();
            let result = release(&env, &reg, &eg);
            prop_assert_eq!(&result, &release(&env, &reg, &eg), "same input, same decision");

            let record_want = oracle(&env.releasability, partner, scheme, &reg);
            match &result {
                Release::Held { reasons } => prop_assert!(!reasons.is_empty()),
                Release::Released { envelope, held } => {
                    prop_assert_eq!(Some(&envelope.releasability), record_want.as_ref(), "record released only as the oracle says");
                    let out = serde_json::to_value(envelope).unwrap();
                    for (ptr, m) in &env.field_markings {
                        let want = oracle(m, partner, scheme, &reg);
                        let ancestor_withheld = envelope.withheld.iter().any(|w| ptr.starts_with(&format!("{w}/")));
                        match envelope.field_markings.get(ptr) {
                            Some(got) => {
                                prop_assert_eq!(Some(got), want.as_ref(), "{} released only as the oracle says", ptr);
                                prop_assert!(!ancestor_withheld, "{} released inside a withheld field", ptr);
                            }
                            None => {
                                prop_assert!(envelope.withheld.contains(ptr), "{} vanished without being withheld", ptr);
                                prop_assert!(held.iter().any(|r| &r.path == ptr), "{} withheld without a reason", ptr);
                                prop_assert!(out.pointer(ptr).is_none(), "{} withheld but still sent", ptr);
                            }
                        }
                    }
                }
            }
            if record_want.is_none() {
                prop_assert!(matches!(result, Release::Held { .. }), "record the oracle holds was released");
            }
        }
    }
}
