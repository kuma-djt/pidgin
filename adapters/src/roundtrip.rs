//! Source to Pidgin and back: decode, validate at the core boundary, rebuild the source from
//! the validated envelopes alone, and compare. Every difference is named; the lossless rate
//! is the share of source fields that come back with the same value.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use pidgin_core::{Envelope, Outcome, Reason, Registry, admit, sha256_hex};
use serde::Serialize;

use crate::fields::{self, Target};
use crate::{Adapter, Context, Decoded};

/// What happened to one source unit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub adapter: &'static str,
    pub input_sha256: String,
    /// One outcome per record in source order, or one quarantine of the whole unit when no
    /// record could be read. A record that is bad on its own is quarantined alone with its own
    /// bytes, and the others still go on. Every quarantine keeps the original bytes.
    pub outcomes: Vec<Outcome>,
    /// Present when every record was accepted. A unit with any record quarantined is not
    /// round-tripped: the rebuild would differ by the quarantined records.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_trip: Option<RoundTrip>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoundTrip {
    /// The rebuilt unit is byte for byte the source unit.
    pub byte_exact: bool,
    /// Source fields that carry data: every field except framing (checksums, lengths,
    /// presence bitmaps), which the encoder rebuilds. The lossless rate counts these.
    pub fields_total: usize,
    /// Data fields that came back with the same value.
    pub fields_recovered: usize,
    /// Every difference, in source order. Empty when `byte_exact`.
    pub differences: Vec<Difference>,
    /// Why the encoder could not rebuild the unit, if it could not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub encode_errors: Vec<Reason>,
}

impl RoundTrip {
    /// Lossless rate in percent.
    pub fn lossless_percent(&self) -> f64 {
        if self.fields_total == 0 { 100.0 } else { 100.0 * self.fields_recovered as f64 / self.fields_total as f64 }
    }
}

/// One field that did not come back the same. `None` means the field is not there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Difference {
    /// Source pointer; empty for a difference outside every field (formatting).
    pub pointer: String,
    pub source: Option<String>,
    pub round_trip: Option<String>,
}

impl Report {
    pub fn accepted(&self) -> bool {
        self.round_trip.is_some()
    }
}

/// Run one source unit through `adapter` and back. Deterministic; never panics.
pub fn run(adapter: &dyn Adapter, src: &[u8], ctx: &Context, reg: &Registry) -> Report {
    let input_sha256 = sha256_hex(src);
    let mut report =
        Report { adapter: adapter.id(), input_sha256: input_sha256.clone(), outcomes: vec![], round_trip: None };
    let values = match adapter.decode(src, ctx) {
        Ok(values) => values,
        Err(mut reasons) => {
            reasons.sort();
            reasons.dedup();
            report.outcomes.push(Outcome::Quarantined { input_sha256, raw_b64: BASE64.encode(src), reasons });
            return report;
        }
    };
    let mut envelopes: Vec<Envelope> = Vec::with_capacity(values.len());
    for unit in &values {
        let outcome = match unit {
            Decoded::Envelope(v) => match serde_json::to_vec(v) {
                Ok(bytes) => admit(&bytes, reg),
                Err(e) => panic_free_quarantine(src, &e.to_string()),
            },
            Decoded::Quarantined { raw, reasons } => {
                let mut reasons = reasons.clone();
                reasons.sort();
                reasons.dedup();
                Outcome::Quarantined { input_sha256: sha256_hex(raw), raw_b64: BASE64.encode(raw), reasons }
            }
        };
        if let Outcome::Accepted { envelope, .. } = &outcome {
            envelopes.push((**envelope).clone());
        }
        report.outcomes.push(outcome);
    }
    if envelopes.len() != values.len() {
        return report;
    }
    report.round_trip = Some(compare(adapter, src, &envelopes));
    report
}

fn panic_free_quarantine(src: &[u8], detail: &str) -> Outcome {
    Outcome::Quarantined {
        input_sha256: sha256_hex(src),
        raw_b64: BASE64.encode(src),
        reasons: vec![Reason {
            path: String::new(),
            code: pidgin_core::ReasonCode::BadFormat,
            detail: format!("envelope did not serialize: {detail}"),
        }],
    }
}

fn compare(adapter: &dyn Adapter, src: &[u8], envelopes: &[Envelope]) -> RoundTrip {
    let source = adapter.source_fields(src).unwrap_or_default();
    let is_data = |p: &str| !matches!(fields::rule_for(adapter.fields(), p), Some(r) if r.target == Target::Framing);
    let fields_total = source.iter().filter(|(p, _)| is_data(p)).count();
    let rebuilt = match adapter.encode(envelopes) {
        Ok(bytes) => bytes,
        Err(mut encode_errors) => {
            encode_errors.sort();
            encode_errors.dedup();
            let differences = source
                .into_iter()
                .map(|(pointer, v)| Difference { pointer, source: Some(v), round_trip: None })
                .collect();
            return RoundTrip { byte_exact: false, fields_total, fields_recovered: 0, differences, encode_errors };
        }
    };
    let back = adapter.source_fields(&rebuilt).unwrap_or_default();
    let back_map: BTreeMap<&str, &str> = back.iter().map(|(p, v)| (p.as_str(), v.as_str())).collect();
    let source_map: BTreeMap<&str, &str> = source.iter().map(|(p, v)| (p.as_str(), v.as_str())).collect();

    let mut differences = Vec::new();
    let mut fields_recovered = 0;
    for (p, v) in &source {
        match back_map.get(p.as_str()) {
            Some(b) if b == v => fields_recovered += usize::from(is_data(p)),
            other => differences.push(Difference {
                pointer: p.clone(),
                source: Some(v.clone()),
                round_trip: other.map(|b| (*b).to_owned()),
            }),
        }
    }
    for (p, v) in &back {
        if !source_map.contains_key(p.as_str()) {
            differences.push(Difference { pointer: p.clone(), source: None, round_trip: Some(v.clone()) });
        }
    }
    // A pointer listed twice would hide a field from the count.
    if source_map.len() != source.len() {
        fields_recovered = 0;
        differences.push(Difference {
            pointer: String::new(),
            source: Some("a source pointer is listed more than once".into()),
            round_trip: None,
        });
    }
    let byte_exact = rebuilt == src;
    if !byte_exact && differences.is_empty() {
        let at = src.iter().zip(&rebuilt).position(|(a, b)| a != b).unwrap_or(src.len().min(rebuilt.len()));
        let show = |b: &[u8]| {
            let end = (at + 24).min(b.len());
            format!("byte {at} of {}: {:?}", b.len(), String::from_utf8_lossy(&b[at.min(end)..end]))
        };
        differences.push(Difference {
            pointer: String::new(),
            source: Some(show(src)),
            round_trip: Some(show(&rebuilt)),
        });
    }
    RoundTrip { byte_exact, fields_total, fields_recovered, differences, encode_errors: vec![] }
}
