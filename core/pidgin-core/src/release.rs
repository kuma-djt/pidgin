//! Egress: what may leave toward one partner, translated into the partner's scheme.
//! See `spec/v0/releasability.md`.
//!
//! The rule engine fails closed. Every decision is a lookup in the loaded registry; a lookup
//! that finds nothing is a reason to hold. There is no default branch: the lints below make a
//! wildcard match arm a build failure in this module.

#![deny(clippy::wildcard_enum_match_arm, clippy::match_wildcard_for_single_variants)]

use serde::Serialize;
use serde_json::Value;

use crate::envelope::{Envelope, Marking};
use crate::reason::{Reason, ReasonCode, Reasons};
use crate::registry::{Equivalence, Pair, Registry, Scheme};

/// Where records are going: one partner (a REL TO code) that reads one marking scheme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Egress {
    partner: String,
    scheme: String,
}

impl Egress {
    /// The partner must be a REL TO code of the target scheme, which must be in the registry.
    pub fn new(partner: &str, scheme: &str, reg: &Registry) -> Result<Egress, Vec<Reason>> {
        let mut r = Reasons::default();
        match reg.scheme(scheme) {
            None => {
                r.push(ReasonCode::MarkingSchemeUnknown, "/scheme", format!("scheme {scheme:?} is not in the registry"))
            }
            Some(s) if !s.rel_to_codes.iter().any(|c| c == partner) => r.push(
                ReasonCode::MarkingRelToUnknown,
                "/partner",
                format!("{partner:?} is not a REL TO code of {scheme}"),
            ),
            Some(_) => {}
        }
        if r.is_empty() {
            Ok(Egress { partner: partner.to_owned(), scheme: scheme.to_owned() })
        } else {
            Err(r.into_sorted())
        }
    }

    pub fn partner(&self) -> &str {
        &self.partner
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }
}

/// What happens to one record at egress.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "release", rename_all = "snake_case")]
pub enum Release {
    /// The record leaves in the partner's scheme. Held fields are removed and listed in the
    /// envelope's `withheld`; `held` says why, for the local evidence report only.
    Released { envelope: Box<Envelope>, held: Vec<Reason> },
    /// Nothing leaves. `reasons` is never empty.
    Held { reasons: Vec<Reason> },
}

impl Release {
    /// Every reason something was held, whether a field or the whole record.
    pub fn reasons(&self) -> &[Reason] {
        match self {
            Release::Released { held, .. } => held,
            Release::Held { reasons } => reasons,
        }
    }
}

/// How markings move from the record's scheme to the partner's.
#[derive(Clone, Copy)]
enum Translation<'a> {
    /// Same scheme: markings go out as they are.
    Same,
    /// A signed equivalence: only its entries cross.
    Signed(&'a Equivalence),
}

/// Decide one record. Deterministic: the same envelope, registry and egress give the same result.
pub fn release(env: &Envelope, reg: &Registry, egress: &Egress) -> Release {
    let held = |path: &str, code, detail: String| Release::Held {
        reasons: vec![Reason { path: path.to_owned(), code, detail }],
    };
    let Some(target) = reg.scheme(&egress.scheme) else {
        let detail = format!("target scheme {} is not in the registry", egress.scheme);
        return held("/releasability", ReasonCode::MarkingSchemeUnknown, detail);
    };
    let from = &env.releasability.scheme;
    let translation = if *from == target.id {
        Translation::Same
    } else {
        match reg.equivalence(from, &target.id) {
            Some(eq) => Translation::Signed(eq),
            None => {
                let detail =
                    format!("no signed equivalence from {from} to {}; no entry means no translation", target.id);
                return held("/releasability/scheme", ReasonCode::EquivalenceMissing, detail);
            }
        }
    };
    let decide = |m: &Marking, path: &str| decide(m, path, egress, target, translation);

    let record = match decide(&env.releasability, "/releasability") {
        Ok(m) => m,
        Err(reasons) => return Release::Held { reasons },
    };

    // BTreeMap order puts a parent pointer before its children, so a held parent is known first.
    let mut held_fields: Vec<Reason> = Vec::new();
    let mut held_ptrs: Vec<(&str, ReasonCode)> = Vec::new();
    let mut field_markings = serde_json::Map::new();
    for (ptr, m) in &env.field_markings {
        let parent = held_ptrs.iter().find(|(h, _)| ptr.starts_with(&format!("{h}/")));
        let outcome = match parent {
            Some((h, code)) => {
                Err(vec![Reason { path: ptr.clone(), code: *code, detail: format!("inside {h}, which is held") }])
            }
            None => decide(m, ptr),
        };
        match outcome {
            Ok(out) => {
                field_markings.insert(ptr.clone(), to_value(&out));
            }
            Err(reasons) => {
                // `decide` never returns an empty list; the fallback keeps the hold regardless.
                let code = reasons.first().map_or(ReasonCode::ReleaseInvalid, |r| r.code);
                held_fields.extend(reasons);
                held_ptrs.push((ptr, code));
            }
        }
    }

    // Build the record as it would leave, then send it back through the boundary. A record
    // the boundary rejects (a held field the envelope requires, or a translation that breaks
    // the high-water mark) is held whole.
    let mut out = to_value(env);
    let inside_held = |ptr: &str| held_ptrs.iter().any(|(h, _)| ptr.starts_with(&format!("{h}/")));
    for (ptr, _) in held_ptrs.iter().filter(|(p, _)| !inside_held(p)) {
        if !remove(&mut out, ptr) {
            held_fields.push(Reason {
                path: (*ptr).to_owned(),
                code: ReasonCode::ReleaseInvalid,
                detail: "cannot withhold one entry of a list; the whole record is held".to_owned(),
            });
            return Release::Held { reasons: sorted(held_fields) };
        }
    }
    if let Value::Object(top) = &mut out {
        top.insert("releasability".to_owned(), to_value(&record));
        top.remove("field_markings");
        if !field_markings.is_empty() {
            top.insert("field_markings".to_owned(), Value::Object(field_markings));
        }
        let mut withheld: Vec<String> = env.withheld.clone();
        withheld.extend(held_ptrs.iter().map(|(p, _)| (*p).to_owned()));
        withheld.sort();
        withheld.dedup();
        top.remove("withheld");
        if !withheld.is_empty() {
            top.insert("withheld".to_owned(), to_value(&withheld));
        }
    }
    match Envelope::from_value(&out, reg) {
        Ok(envelope) => Release::Released { envelope: Box::new(envelope), held: sorted(held_fields) },
        Err(reasons) => {
            held_fields.extend(reasons.into_iter().map(|r| Reason {
                path: r.path,
                code: ReasonCode::ReleaseInvalid,
                detail: format!("after holds and translation the record fails {}: {}", r.code.as_str(), r.detail),
            }));
            Release::Held { reasons: sorted(held_fields) }
        }
    }
}

/// One marking toward one partner: released in the target scheme, or held with every reason.
fn decide(
    m: &Marking,
    path: &str,
    egress: &Egress,
    target: &Scheme,
    translation: Translation,
) -> Result<Marking, Vec<Reason>> {
    let mut r = Reasons::default();
    let partner = &egress.partner;
    match &m.rel_to {
        None => r.push(
            ReasonCode::RelToExcludesPartner,
            path,
            format!("no REL TO list, so it releases to no partner, not {partner}"),
        ),
        Some(list) if !list.contains(partner) => r.push(
            ReasonCode::RelToExcludesPartner,
            path,
            format!("REL TO [{}] does not include {partner}", list.join(", ")),
        ),
        Some(_) => {}
    }
    let not_representable = |r: &mut Reasons, what: String| {
        r.push(ReasonCode::MarkingNotRepresentable, path, format!("{} cannot represent {what}", target.id));
    };
    let level = match translation {
        Translation::Same => Some(m.level.clone()),
        Translation::Signed(eq) => {
            let to = entry(&eq.levels, &m.level);
            if to.is_none() {
                not_representable(&mut r, format!("level {}: no entry in {}", m.level, signed(eq)));
            }
            to
        }
    };
    let mut dissem = Vec::new();
    for control in m.dissem.iter().flatten() {
        match translation {
            Translation::Same => dissem.push(control.clone()),
            Translation::Signed(eq) => match entry(&eq.dissem, control) {
                Some(to) => dissem.push(to),
                None => not_representable(&mut r, format!("control {control}: no entry in {}", signed(eq))),
            },
        }
    }
    for code in m.rel_to.iter().flatten().filter(|c| !target.rel_to_codes.contains(c)) {
        not_representable(&mut r, format!("REL TO {code}"));
    }
    match level {
        Some(level) if r.is_empty() => Ok(Marking {
            scheme: target.id.clone(),
            level,
            dissem: m.dissem.as_ref().map(|_| dissem),
            rel_to: m.rel_to.clone(),
            originator: m.originator.clone(),
        }),
        Some(_) | None => Err(r.into_sorted()),
    }
}

/// The equivalence entry for `from`, if the table has one.
fn entry(pairs: &[Pair], from: &str) -> Option<String> {
    pairs.iter().find(|p| p.from == from).map(|p| p.to.clone())
}

fn signed(eq: &Equivalence) -> String {
    format!("{} v{} (signed by {})", eq.id, eq.version, eq.signed_by)
}

fn sorted(mut reasons: Vec<Reason>) -> Vec<Reason> {
    reasons.sort();
    reasons.dedup();
    reasons
}

/// Serializing the core types cannot fail: every map key is a string and every float is finite.
/// If it ever did, the null fails boundary validation and the record is held.
fn to_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// Remove the value at `ptr` from its parent object. False if the parent is not an object.
fn remove(v: &mut Value, ptr: &str) -> bool {
    let Some((parent, last)) = ptr.rsplit_once('/') else {
        return false;
    };
    let key = last.replace("~1", "/").replace("~0", "~");
    match v.pointer_mut(parent) {
        Some(Value::Object(map)) => map.remove(&key).is_some(),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_)) | None => false,
    }
}
