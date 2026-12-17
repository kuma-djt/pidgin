//! The releasability report for one egress: evidence first, then every record.
//! See `spec/v0/releasability.md`.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::admit::{Outcome, admit};
use crate::envelope::Envelope;
use crate::reason::Reason;
use crate::registry::Registry;
use crate::release::{Egress, Release, release};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    /// Leads the report: what was held and why, before anything that passed.
    pub evidence: Evidence,
    pub records: Vec<Record>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Evidence {
    pub egress: Egress,
    pub counts: Counts,
    /// Every signed equivalence a released or held record was translated through.
    pub equivalences: Vec<EquivalenceRef>,
    /// Every record and field held for releasability, sorted by input then path.
    pub held: Vec<Held>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub inputs: usize,
    /// Failed admission; never reached the rule engine.
    pub quarantined: usize,
    pub released: usize,
    /// Released with at least one field withheld.
    pub released_partial: usize,
    pub held_records: usize,
    pub held_fields: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct EquivalenceRef {
    pub id: String,
    pub version: u32,
    pub from_scheme: String,
    pub to_scheme: String,
    pub signed_by: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Held {
    pub input: String,
    pub record_id: String,
    /// `record` when nothing of the record left, `field` when only this field was withheld.
    pub scope: Scope,
    #[serde(flatten)]
    pub reason: Reason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Record,
    Field,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Record {
    pub input: String,
    #[serde(flatten)]
    pub result: RecordResult,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RecordResult {
    /// Failed admission. The reasons are boundary reasons, not releasability holds.
    Quarantined {
        reasons: Vec<Reason>,
    },
    Released {
        envelope: Box<Envelope>,
    },
    Held,
}

/// Admit each named input, then release it toward `egress`. Inputs are reported in the order
/// given; the CLI sorts them by name. Deterministic.
pub fn report(inputs: &[(String, Vec<u8>)], reg: &Registry, egress: &Egress) -> Report {
    let mut counts = Counts {
        inputs: inputs.len(),
        quarantined: 0,
        released: 0,
        released_partial: 0,
        held_records: 0,
        held_fields: 0,
    };
    let mut held = Vec::new();
    let mut schemes = BTreeSet::new();
    let mut records = Vec::with_capacity(inputs.len());
    for (input, bytes) in inputs {
        let result = match admit(bytes, reg) {
            Outcome::Quarantined { reasons, .. } => {
                counts.quarantined += 1;
                RecordResult::Quarantined { reasons }
            }
            Outcome::Accepted { envelope, .. } => {
                schemes.insert(envelope.releasability.scheme.clone());
                let (scope, reasons, result) = match release(&envelope, reg, egress) {
                    Release::Released { envelope: out, held: fields } => {
                        counts.released += 1;
                        counts.released_partial += usize::from(!fields.is_empty());
                        counts.held_fields += fields.len();
                        (Scope::Field, fields, RecordResult::Released { envelope: out })
                    }
                    Release::Held { reasons } => {
                        counts.held_records += 1;
                        (Scope::Record, reasons, RecordResult::Held)
                    }
                };
                held.extend(reasons.into_iter().map(|reason| Held {
                    input: input.clone(),
                    record_id: envelope.record_id.clone(),
                    scope,
                    reason,
                }));
                result
            }
        };
        records.push(Record { input: input.clone(), result });
    }
    let equivalences = schemes
        .iter()
        .filter_map(|from| reg.equivalence(from, egress.scheme()))
        .map(|e| EquivalenceRef {
            id: e.id.clone(),
            version: e.version,
            from_scheme: e.from_scheme.clone(),
            to_scheme: e.to_scheme.clone(),
            signed_by: e.signed_by.clone(),
        })
        .collect();
    Report { evidence: Evidence { egress: egress.clone(), counts, equivalences, held }, records }
}
