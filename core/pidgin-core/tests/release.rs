//! The releasability rule engine with the fictional Ruritania and Syldavia schemes.
//! RUR and SYL are both REL TO codes; RURITANIA and SYLDAVIA are their marking schemes. The
//! example registry signs one equivalence, Ruritania to Syldavia, for OPEN, GUARDED and NO-PRESS.

mod common;

use pidgin_core::{Egress, Envelope, Outcome, Registry, Release, admit, release};
use serde_json::{Value, json};

use common::{read, registry};

/// The spec's valid envelope after `edit`, admitted against the example registry.
fn envelope(edit: impl FnOnce(&mut Value)) -> Envelope {
    let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/envelope.valid.json")).unwrap();
    edit(&mut v);
    match admit(&serde_json::to_vec(&v).unwrap(), &registry()) {
        Outcome::Accepted { envelope, .. } => *envelope,
        Outcome::Quarantined { reasons, .. } => panic!("test record must be valid: {reasons:?}"),
    }
}

fn egress(partner: &str, scheme: &str) -> Egress {
    Egress::new(partner, scheme, &registry()).unwrap()
}

/// (path, code) for every reason, in order.
fn held(r: &Release) -> Vec<(String, &'static str)> {
    r.reasons().iter().map(|r| (r.path.clone(), r.code.as_str())).collect()
}

fn released(r: Release) -> Envelope {
    match r {
        Release::Released { envelope, .. } => *envelope,
        Release::Held { reasons } => panic!("expected a release, held: {reasons:?}"),
    }
}

/// Marked for Ruritania alone, on the record and on the position.
fn rur_only(v: &mut Value) {
    v["releasability"]["rel_to"] = json!(["RUR"]);
    v["field_markings"]["/space/position"]["rel_to"] = json!(["RUR"]);
}

#[test]
fn same_scheme_release_carries_markings_unchanged() {
    let env = envelope(|_| {});
    let out = released(release(&env, &registry(), &egress("SYL", "RURITANIA")));
    assert_eq!(out.releasability, env.releasability);
    assert_eq!(out.field_markings, env.field_markings);
    assert!(out.withheld.is_empty());
}

#[test]
fn a_record_marked_for_ruritania_never_reaches_syldavia() {
    let env = envelope(rur_only);
    for scheme in ["RURITANIA", "SYLDAVIA"] {
        let r = release(&env, &registry(), &egress("SYL", scheme));
        assert!(matches!(r, Release::Held { .. }), "toward SYL in {scheme}");
        assert_eq!(held(&r), [("/releasability".to_owned(), "rel_to_excludes_partner")]);
    }
    // The same record does reach Ruritania.
    released(release(&env, &registry(), &egress("RUR", "RURITANIA")));
}

#[test]
fn a_record_marked_for_syldavia_never_reaches_ruritania() {
    let env = envelope(|v| {
        v["releasability"]["rel_to"] = json!(["SYL"]);
        v["field_markings"]["/space/position"]["rel_to"] = json!(["SYL"]);
    });
    let r = release(&env, &registry(), &egress("RUR", "RURITANIA"));
    assert_eq!(held(&r), [("/releasability".to_owned(), "rel_to_excludes_partner")]);
}

#[test]
fn no_rel_to_list_releases_to_no_partner() {
    let env = envelope(|v| {
        v["releasability"].as_object_mut().unwrap().remove("rel_to");
        v.as_object_mut().unwrap().remove("field_markings");
    });
    let r = release(&env, &registry(), &egress("RUR", "RURITANIA"));
    assert_eq!(held(&r), [("/releasability".to_owned(), "rel_to_excludes_partner")]);
}

#[test]
fn cross_scheme_translates_through_the_signed_table() {
    let env = envelope(|v| {
        v["releasability"]["dissem"] = json!(["NO-PRESS"]);
        v["field_markings"]["/space/position"]["rel_to"] = json!(["RUR", "SYL"]);
    });
    let out = released(release(&env, &registry(), &egress("SYL", "SYLDAVIA")));
    let m = &out.releasability;
    assert_eq!((m.scheme.as_str(), m.level.as_str()), ("SYLDAVIA", "RESTRICTED"));
    assert_eq!(m.dissem.as_deref(), Some(&["NO-EXPORT".to_owned()][..]));
    assert_eq!(out.field_markings["/space/position"].level, "PUBLIC");
    // The partner's own registry admits what left.
    let bytes = serde_json::to_vec(&out).unwrap();
    assert!(admit(&bytes, &registry()).is_accepted());
}

#[test]
fn a_field_the_target_cannot_represent_is_withheld_not_downgraded() {
    // The position is releasable to LEAGUE, a code Syldavia does not have.
    let env = envelope(|_| {});
    let r = release(&env, &registry(), &egress("SYL", "SYLDAVIA"));
    assert_eq!(held(&r), [("/space/position".to_owned(), "marking_not_representable")]);
    let out = released(r);
    assert_eq!(out.withheld, ["/space/position"]);
    assert!(out.field_markings.is_empty());
    let Value::Object(space) = serde_json::to_value(&out.space).unwrap() else { panic!("space is present") };
    assert!(!space.contains_key("position"), "a held field does not leave");
}

#[test]
fn a_level_with_no_entry_holds_the_record() {
    let env = envelope(|v| v["releasability"]["level"] = "SEALED".into());
    let r = release(&env, &registry(), &egress("SYL", "SYLDAVIA"));
    assert_eq!(held(&r), [("/releasability".to_owned(), "marking_not_representable")]);
    assert!(r.reasons()[0].detail.contains("rur-to-syl v1 (signed by Fictional Joint Marking Board)"));
}

#[test]
fn a_control_with_no_entry_holds_the_record() {
    let env = envelope(|v| v["releasability"]["dissem"] = json!(["PALACE-ONLY"]));
    let r = release(&env, &registry(), &egress("SYL", "SYLDAVIA"));
    assert_eq!(held(&r), [("/releasability".to_owned(), "marking_not_representable")]);
}

#[test]
fn a_missing_equivalence_fails_closed() {
    // A Syldavian record toward Ruritania: the only signed table runs the other way.
    let env = envelope(|v| {
        v["releasability"] = json!({"scheme": "SYLDAVIA", "level": "PUBLIC", "rel_to": ["RUR", "SYL"]});
        v.as_object_mut().unwrap().remove("field_markings");
    });
    let r = release(&env, &registry(), &egress("RUR", "RURITANIA"));
    assert_eq!(held(&r), [("/releasability/scheme".to_owned(), "equivalence_missing")]);

    // With the table removed, Ruritania to Syldavia fails closed too.
    let mut reg = registry();
    reg.equivalences.clear();
    let r = release(&envelope(|_| {}), &reg, &egress("SYL", "SYLDAVIA"));
    assert_eq!(held(&r), [("/releasability/scheme".to_owned(), "equivalence_missing")]);
}

#[test]
fn holding_a_required_field_holds_the_record() {
    let env = envelope(|v| {
        v["field_markings"]["/time/observed_at_ns"] =
            json!({"scheme": "RURITANIA", "level": "OPEN", "rel_to": ["RUR", "SYL", "LEAGUE"]});
    });
    let r = release(&env, &registry(), &egress("SYL", "SYLDAVIA"));
    assert!(matches!(r, Release::Held { .. }));
    let codes: Vec<_> = held(&r).into_iter().map(|(_, c)| c).collect();
    assert!(codes.contains(&"release_invalid"), "{codes:?}");
}

#[test]
fn a_child_of_a_held_field_is_held_with_it() {
    let env = envelope(|v| {
        v["field_markings"]["/space"] =
            json!({"scheme": "RURITANIA", "level": "OPEN", "rel_to": ["RUR", "SYL", "GRS"]});
        v["field_markings"]["/space/position"]["rel_to"] = json!(["RUR", "SYL", "GRS"]);
    });
    let r = release(&env, &registry(), &egress("SYL", "SYLDAVIA"));
    assert_eq!(
        held(&r),
        [
            ("/space".to_owned(), "marking_not_representable"),
            ("/space/position".to_owned(), "marking_not_representable")
        ]
    );
    assert_eq!(released(r).withheld, ["/space", "/space/position"]);
}

#[test]
fn egress_must_name_a_known_scheme_and_partner() {
    let reg = registry();
    let code = |p: &str, s: &str| Egress::new(p, s, &reg).unwrap_err()[0].code.as_str();
    assert_eq!(code("SYL", "ATLANTIS"), "marking_scheme_unknown");
    assert_eq!(code("LEAGUE", "SYLDAVIA"), "marking_rel_to_unknown");
}

#[test]
fn withheld_must_name_a_missing_markable_field() {
    let reg: Registry = registry();
    let codes = |w: Value| {
        let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/envelope.valid.json")).unwrap();
        v["withheld"] = w;
        admit(&serde_json::to_vec(&v).unwrap(), &reg).reasons().iter().map(|r| r.code.as_str()).collect::<Vec<_>>()
    };
    assert_eq!(codes(json!(["/uncertainty/stale"])), Vec::<&str>::new());
    assert_eq!(codes(json!(["/space/position"])), ["not_allowed_value"]);
    assert_eq!(codes(json!(["/payload/raw_b64"])), ["bad_format"]);
    assert_eq!(codes(json!(["/uncertainty/stale", "/uncertainty/stale"])), ["duplicate"]);
}

#[test]
fn report_leads_with_every_hold_and_names_the_signed_table() {
    use pidgin_core::report::{RecordResult, Scope, report};
    let reg = registry();
    let rur_only = serde_json::to_vec(&{
        let mut v: Value = serde_json::from_slice(&read("spec/v0/examples/envelope.valid.json")).unwrap();
        rur_only(&mut v);
        v
    })
    .unwrap();
    let inputs = vec![
        ("a-valid.json".to_owned(), read("spec/v0/examples/envelope.valid.json")),
        ("b-rur-only.json".to_owned(), rur_only),
        ("c-garbage.bin".to_owned(), b"not json".to_vec()),
    ];
    let rep = report(&inputs, &reg, &egress("SYL", "SYLDAVIA"));
    let c = &rep.evidence.counts;
    assert_eq!(
        (c.inputs, c.released, c.released_partial, c.held_records, c.held_fields, c.quarantined),
        (3, 1, 1, 1, 1, 1)
    );
    let held: Vec<_> = rep
        .evidence
        .held
        .iter()
        .map(|h| (h.input.as_str(), h.scope, h.reason.path.as_str(), h.reason.code.as_str()))
        .collect();
    assert_eq!(
        held,
        [
            ("a-valid.json", Scope::Field, "/space/position", "marking_not_representable"),
            ("b-rur-only.json", Scope::Record, "/releasability", "rel_to_excludes_partner"),
        ]
    );
    assert_eq!(rep.evidence.equivalences[0].signed_by, "Fictional Joint Marking Board");
    assert!(matches!(rep.records[2].result, RecordResult::Quarantined { .. }));

    // The evidence comes first in the serialized report, and two runs give the same bytes.
    let bytes = serde_json::to_vec(&rep).unwrap();
    assert!(bytes.starts_with(br#"{"evidence":"#));
    assert_eq!(bytes, serde_json::to_vec(&report(&inputs, &reg, &egress("SYL", "SYLDAVIA"))).unwrap());
}
