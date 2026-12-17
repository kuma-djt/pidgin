//! The boundary: raw bytes in, exactly one outcome out. Never panics on any input.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::envelope::Envelope;
use crate::reason::{Reason, ReasonCode};
use crate::registry::Registry;

/// Inputs larger than this are quarantined without being parsed.
pub const MAX_RECORD_BYTES: usize = 1 << 20;

/// What happened to one input.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Accepted {
        input_sha256: String,
        envelope: Box<Envelope>,
    },
    /// Keeps the original bytes so nothing is lost; `reasons` is never empty.
    Quarantined {
        input_sha256: String,
        raw_b64: String,
        reasons: Vec<Reason>,
    },
}

impl Outcome {
    pub fn is_accepted(&self) -> bool {
        matches!(self, Outcome::Accepted { .. })
    }

    /// Reasons, empty when accepted.
    pub fn reasons(&self) -> &[Reason] {
        match self {
            Outcome::Accepted { .. } => &[],
            Outcome::Quarantined { reasons, .. } => reasons,
        }
    }
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Validate one record. Deterministic: the same bytes and registry give the same outcome.
pub fn admit(input: &[u8], reg: &Registry) -> Outcome {
    let input_sha256 = sha256_hex(input);
    let quarantine = |reasons: Vec<Reason>| Outcome::Quarantined {
        input_sha256: input_sha256.clone(),
        raw_b64: BASE64.encode(input),
        reasons,
    };
    if input.len() > MAX_RECORD_BYTES {
        return quarantine(vec![Reason {
            path: String::new(),
            code: ReasonCode::TooLarge,
            detail: format!("{} bytes is over the {MAX_RECORD_BYTES}-byte limit", input.len()),
        }]);
    }
    // serde_json caps nesting at 128 and rejects invalid UTF-8, NaN and infinity.
    let value: serde_json::Value = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => {
            return quarantine(vec![Reason { path: String::new(), code: ReasonCode::NotJson, detail: e.to_string() }]);
        }
    };
    match Envelope::from_value(&value, reg) {
        Ok(envelope) => Outcome::Accepted { input_sha256, envelope: Box::new(envelope) },
        Err(reasons) => quarantine(reasons),
    }
}

/// Canonical JSON bytes for an outcome: the bytes the double-run hash covers.
/// Field order is fixed by the types and every map is ordered, so output is stable.
pub fn canonical_json(outcome: &Outcome) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(outcome)
}
