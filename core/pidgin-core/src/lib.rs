//! Pidgin core: the envelope, tri-state values, boundary validation, quarantine and the
//! releasability rule engine.
//!
//! The runtime path is deterministic: no wall-clock time, no randomness, no unordered
//! maps in output, no model. See `docs/standing-rules.md`.
//!
//! ```
//! use pidgin_core::{admit, Registry};
//! let reg = Registry::from_json(include_bytes!("../../../spec/v0/examples/registry.fictional.json")).unwrap();
//! let outcome = admit(b"not json", &reg);
//! assert!(!outcome.is_accepted());
//! assert_eq!(outcome.reasons()[0].code.as_str(), "not_json");
//! ```

#![forbid(unsafe_code)]

mod admit;
pub mod declaration;
pub mod envelope;
mod read;
mod reason;
pub mod registry;
pub mod release;
pub mod report;
mod tri;

pub use admit::{MAX_RECORD_BYTES, Outcome, admit, canonical_json, sha256_hex};
pub use declaration::Declaration;
pub use envelope::{Envelope, Instant, MAX_SAFE_INTEGER, SPEC_VERSION, SPEC_VERSIONS, spec_version_for};
pub use reason::{Reason, ReasonCode};
pub use registry::Registry;
pub use release::{Egress, Release, release};
pub use tri::Tri;
