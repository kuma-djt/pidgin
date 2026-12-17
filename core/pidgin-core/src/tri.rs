//! Tri-state values: present, unknown or absent. Missing never becomes zero.

use serde::{Serialize, Serializer};

/// A primitive the source may have sent, said it does not know, or never sent.
///
/// There is deliberately no `Default`, `unwrap_or` or conversion to `Option`: reading a
/// value means matching all three states.
#[derive(Debug, Clone, PartialEq)]
pub enum Tri<T> {
    Present(T),
    /// The source said it does not know. Encoded as `{"$unknown": true}`.
    Unknown,
    /// The source never sent it. Encoded by omitting the key.
    Absent,
}

impl<T> Tri<T> {
    pub fn is_absent(&self) -> bool {
        matches!(self, Tri::Absent)
    }

    pub fn as_ref(&self) -> Tri<&T> {
        match self {
            Tri::Present(v) => Tri::Present(v),
            Tri::Unknown => Tri::Unknown,
            Tri::Absent => Tri::Absent,
        }
    }
}

/// The JSON sentinel for an unknown value.
pub const UNKNOWN_KEY: &str = "$unknown";

#[derive(Serialize)]
struct UnknownSentinel {
    #[serde(rename = "$unknown")]
    unknown: bool,
}

impl<T: Serialize> Serialize for Tri<T> {
    /// `Absent` must be skipped by the containing struct
    /// (`#[serde(skip_serializing_if = "Tri::is_absent")]`). Serializing it directly is an
    /// error, never an invented value.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Tri::Present(v) => v.serialize(s),
            Tri::Unknown => UnknownSentinel { unknown: true }.serialize(s),
            Tri::Absent => Err(serde::ser::Error::custom("an absent value must be omitted, not serialized")),
        }
    }
}
