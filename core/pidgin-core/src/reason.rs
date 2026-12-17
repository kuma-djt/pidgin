//! Quarantine reasons: a machine-readable code, the path that failed and a plain-words detail.

use serde::Serialize;

/// Why something was quarantined. The set matches `spec/v0/quarantine.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    TooLarge,
    NotJson,
    NotObject,
    UnknownField,
    MissingRequired,
    UnknownNotAllowed,
    NullNotAllowed,
    WrongType,
    BadFormat,
    OutOfRange,
    NotAllowedValue,
    EmptyValue,
    Duplicate,
    UnsupportedVersion,
    MarkingMissing,
    MarkingUnknown,
    MarkingSchemeUnknown,
    MarkingLevelUnknown,
    MarkingControlUnknown,
    MarkingRelToUnknown,
    MarkingCrossScheme,
    MarkingAboveRecord,
    FieldMarkingTargetMissing,
    ReadingMissing,
    ReadingUnexpected,
    UnitMismatch,
    EvidenceDangling,
    ApprovalWithoutEvidence,
    NotFictional,
}

impl ReasonCode {
    /// The snake_case name used on the wire and in fixture manifests.
    pub fn as_str(self) -> &'static str {
        use ReasonCode::*;
        match self {
            TooLarge => "too_large",
            NotJson => "not_json",
            NotObject => "not_object",
            UnknownField => "unknown_field",
            MissingRequired => "missing_required",
            UnknownNotAllowed => "unknown_not_allowed",
            NullNotAllowed => "null_not_allowed",
            WrongType => "wrong_type",
            BadFormat => "bad_format",
            OutOfRange => "out_of_range",
            NotAllowedValue => "not_allowed_value",
            EmptyValue => "empty_value",
            Duplicate => "duplicate",
            UnsupportedVersion => "unsupported_version",
            MarkingMissing => "marking_missing",
            MarkingUnknown => "marking_unknown",
            MarkingSchemeUnknown => "marking_scheme_unknown",
            MarkingLevelUnknown => "marking_level_unknown",
            MarkingControlUnknown => "marking_control_unknown",
            MarkingRelToUnknown => "marking_rel_to_unknown",
            MarkingCrossScheme => "marking_cross_scheme",
            MarkingAboveRecord => "marking_above_record",
            FieldMarkingTargetMissing => "field_marking_target_missing",
            ReadingMissing => "reading_missing",
            ReadingUnexpected => "reading_unexpected",
            UnitMismatch => "unit_mismatch",
            EvidenceDangling => "evidence_dangling",
            ApprovalWithoutEvidence => "approval_without_evidence",
            NotFictional => "not_fictional",
        }
    }
}

/// One failed check.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Reason {
    /// JSON pointer to the value that failed; empty for the whole input.
    pub path: String,
    pub code: ReasonCode,
    pub detail: String,
}

/// Collects every violation found instead of stopping at the first.
#[derive(Debug, Default)]
pub struct Reasons(Vec<Reason>);

impl Reasons {
    pub fn push(&mut self, code: ReasonCode, path: &str, detail: impl Into<String>) {
        self.0.push(Reason { path: path.to_owned(), code, detail: detail.into() });
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Sorted by path, then code, then detail, without repeats, so output is deterministic.
    pub fn into_sorted(mut self) -> Vec<Reason> {
        self.0.sort();
        self.0.dedup();
        self.0
    }
}
