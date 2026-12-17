//! The marking registry: schemes with ordered levels, controls, REL TO codes, and signed
//! cross-scheme equivalences. See `spec/v0/marking-registry.md`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::reason::{Reason, ReasonCode, Reasons};

pub const REGISTRY_VERSION: &str = "0.1.0";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub registry_version: String,
    pub schemes: Vec<Scheme>,
    #[serde(default)]
    pub equivalences: Vec<Equivalence>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scheme {
    pub id: String,
    pub fictional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Lowest first.
    pub levels: Vec<String>,
    pub dissem_controls: Vec<String>,
    pub rel_to_codes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Equivalence {
    pub id: String,
    pub version: u32,
    pub from_scheme: String,
    pub to_scheme: String,
    pub signed_by: String,
    pub levels: Vec<Pair>,
    /// Dissemination controls. A control not listed cannot cross, so a field carrying it is held.
    #[serde(default)]
    pub dissem: Vec<Pair>,
}

/// One entry of an equivalence: a value of the source scheme and its counterpart in the target.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub from: String,
    pub to: String,
}

impl Equivalence {
    /// The target level for `level`, if this table has an entry for it.
    pub fn level(&self, level: &str) -> Option<&str> {
        lookup(&self.levels, level)
    }

    /// The target control for `control`, if this table has an entry for it.
    pub fn control(&self, control: &str) -> Option<&str> {
        lookup(&self.dissem, control)
    }
}

fn lookup<'a>(pairs: &'a [Pair], from: &str) -> Option<&'a str> {
    pairs.iter().find(|p| p.from == from).map(|p| p.to.as_str())
}

impl Scheme {
    /// Position of `level` in this scheme's order, lowest first.
    pub fn rank(&self, level: &str) -> Option<usize> {
        self.levels.iter().position(|l| l == level)
    }
}

/// Turn a serde_json error into a reason. serde gives no JSON pointer, so the detail
/// carries the line and column.
pub(crate) fn serde_reason(e: &serde_json::Error) -> Reason {
    use serde_json::error::Category;
    let msg = e.to_string();
    let code = match e.classify() {
        Category::Io | Category::Syntax | Category::Eof => ReasonCode::NotJson,
        Category::Data if msg.starts_with("unknown field") => ReasonCode::UnknownField,
        Category::Data if msg.starts_with("missing field") => ReasonCode::MissingRequired,
        Category::Data if msg.starts_with("unknown variant") => ReasonCode::NotAllowedValue,
        Category::Data => ReasonCode::WrongType,
    };
    Reason { path: String::new(), code, detail: msg }
}

fn unique(r: &mut Reasons, path: &str, items: &[String], non_empty: bool) {
    if non_empty && items.is_empty() {
        r.push(ReasonCode::EmptyValue, path, "must have at least one entry");
    }
    let mut seen = BTreeSet::new();
    for (i, s) in items.iter().enumerate() {
        let p = format!("{path}/{i}");
        if s.is_empty() {
            r.push(ReasonCode::EmptyValue, &p, "must not be empty");
        } else if !seen.insert(s) {
            r.push(ReasonCode::Duplicate, &p, format!("{s:?} appears more than once"));
        }
    }
}

/// Each `from` appears once and every value belongs to its scheme.
fn check_pairs(
    r: &mut Reasons,
    p: &str,
    pairs: &[Pair],
    (from, to): (Option<&Vec<String>>, Option<&Vec<String>>),
    code: ReasonCode,
    e: &Equivalence,
) {
    let mut seen = BTreeSet::new();
    for (j, m) in pairs.iter().enumerate() {
        let mp = format!("{p}/{j}");
        if !seen.insert(&m.from) {
            r.push(ReasonCode::Duplicate, &format!("{mp}/from"), format!("{:?} is mapped more than once", m.from));
        }
        for (key, value, scheme, known) in [("from", &m.from, &e.from_scheme, from), ("to", &m.to, &e.to_scheme, to)] {
            if known.is_some_and(|k| !k.contains(value)) {
                r.push(code, &format!("{mp}/{key}"), format!("{value:?} is not defined by {scheme}"));
            }
        }
    }
}

impl Registry {
    /// Parse and check a registry. Every problem found is returned.
    pub fn from_json(bytes: &[u8]) -> Result<Registry, Vec<Reason>> {
        let reg: Registry = serde_json::from_slice(bytes).map_err(|e| vec![serde_reason(&e)])?;
        let mut r = Reasons::default();
        reg.check(&mut r);
        if r.is_empty() { Ok(reg) } else { Err(r.into_sorted()) }
    }

    pub fn scheme(&self, id: &str) -> Option<&Scheme> {
        self.schemes.iter().find(|s| s.id == id)
    }

    /// The signed equivalence from one scheme to another. A registry holds at most one per
    /// pair, so there is never a choice to make.
    pub fn equivalence(&self, from: &str, to: &str) -> Option<&Equivalence> {
        self.equivalences.iter().find(|e| e.from_scheme == from && e.to_scheme == to)
    }

    fn check(&self, r: &mut Reasons) {
        if self.registry_version != REGISTRY_VERSION {
            r.push(
                ReasonCode::UnsupportedVersion,
                "/registry_version",
                format!("registry version {:?} is not supported; expected {REGISTRY_VERSION}", self.registry_version),
            );
        }
        let ids: Vec<String> = self.schemes.iter().map(|s| s.id.clone()).collect();
        unique(r, "/schemes", &ids, false);
        for (i, s) in self.schemes.iter().enumerate() {
            let p = format!("/schemes/{i}");
            unique(r, &format!("{p}/levels"), &s.levels, true);
            unique(r, &format!("{p}/dissem_controls"), &s.dissem_controls, false);
            unique(r, &format!("{p}/rel_to_codes"), &s.rel_to_codes, false);
        }
        let eq_ids: Vec<String> = self.equivalences.iter().map(|e| e.id.clone()).collect();
        unique(r, "/equivalences", &eq_ids, false);
        let pairs: Vec<String> =
            self.equivalences.iter().map(|e| format!("{} to {}", e.from_scheme, e.to_scheme)).collect();
        unique(r, "/equivalences", &pairs, false);
        for (i, e) in self.equivalences.iter().enumerate() {
            self.check_equivalence(r, &format!("/equivalences/{i}"), e);
        }
    }

    fn check_equivalence(&self, r: &mut Reasons, p: &str, e: &Equivalence) {
        if e.version == 0 {
            r.push(ReasonCode::OutOfRange, &format!("{p}/version"), "version starts at 1");
        }
        if e.signed_by.is_empty() {
            r.push(ReasonCode::EmptyValue, &format!("{p}/signed_by"), "an equivalence must name who signed it");
        }
        if e.from_scheme == e.to_scheme {
            r.push(
                ReasonCode::NotAllowedValue,
                &format!("{p}/to_scheme"),
                "an equivalence maps between two different schemes",
            );
        }
        let from = self.scheme(&e.from_scheme);
        let to = self.scheme(&e.to_scheme);
        for (key, name, found) in [("from_scheme", &e.from_scheme, from), ("to_scheme", &e.to_scheme, to)] {
            if found.is_none() {
                r.push(
                    ReasonCode::MarkingSchemeUnknown,
                    &format!("{p}/{key}"),
                    format!("scheme {name:?} is not in this registry"),
                );
            }
        }
        let (from_levels, to_levels) = (from.map(|s| &s.levels), to.map(|s| &s.levels));
        check_pairs(r, &format!("{p}/levels"), &e.levels, (from_levels, to_levels), ReasonCode::MarkingLevelUnknown, e);
        let (from_dissem, to_dissem) = (from.map(|s| &s.dissem_controls), to.map(|s| &s.dissem_controls));
        check_pairs(
            r,
            &format!("{p}/dissem"),
            &e.dissem,
            (from_dissem, to_dissem),
            ReasonCode::MarkingControlUnknown,
            e,
        );
    }

    /// Reasons for every scheme not marked fictional. Registry files committed to the public
    /// repo must pass this: real marking tables are never published.
    pub fn non_fictional(&self) -> Vec<Reason> {
        let mut r = Reasons::default();
        for (i, s) in self.schemes.iter().enumerate() {
            if !s.fictional {
                r.push(
                    ReasonCode::NotFictional,
                    &format!("/schemes/{i}/fictional"),
                    format!("scheme {:?} is not marked fictional", s.id),
                );
            }
        }
        r.into_sorted()
    }
}
