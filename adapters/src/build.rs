//! Turning a decoded source record into envelope JSON. The header, provenance, marking and
//! payload are the same for every adapter; the adapter supplies the primitives.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use pidgin_core::envelope::{Detection, Hop, Identity, SourceId, Space, Time, Uncertainty};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri, sha256_hex, spec_version_for};
use serde_json::{Value, json};

use crate::{Adapter, Context, fields};

/// The primitives an adapter decoded from one source record.
#[derive(Debug, Clone)]
pub struct Record {
    pub entity_id: String,
    /// One of the envelope's entity kinds.
    pub kind: &'static str,
    pub native_id: String,
    pub observed_at: Tri<Instant>,
    pub source_clock: Tri<String>,
    pub valid_until: Tri<Instant>,
    pub space: Tri<Space>,
    pub uncertainty: Tri<Uncertainty>,
    /// A sensor detection; an observation only.
    pub detection: Tri<Detection>,
    /// Steps after decoding that computed a primitive from others the record carries, each
    /// named with the hash of its declared method ([`crate::derive`]).
    pub derived: Vec<Hop>,
    pub originator: Tri<String>,
    /// Source fields carried as-is, keyed by source pointer.
    pub extensions: BTreeMap<String, Value>,
}

/// `sha256:<hex>` of the adapter's rendered field table: the source schema the mapping was
/// built against. Changes whenever a field rule changes.
pub fn schema_hash(a: &dyn Adapter) -> String {
    format!("sha256:{}", sha256_hex(fields::render(a.id(), a.public_specs(), a.fields()).as_bytes()))
}

/// `sha256:<hex>` of the adapter's committed declaration.
pub fn mapping_hash(a: &dyn Adapter) -> String {
    format!("sha256:{}", sha256_hex(a.declaration()))
}

/// A UUIDv7 taken from the input, never generated: the time part is the received time in
/// milliseconds (zero when unknown) and the rest comes from the SHA-256 of the record's
/// content (`content`: the envelope without its record_id) and its index in the source unit.
/// Two records share an ID only when they are the same record: same bytes, same document
/// context, same received time, same place in their unit. When triage fixes one bad record in
/// place and runs the unit again, the records already delivered keep their IDs, so nothing is
/// sent twice under a new one.
pub fn record_id(received_at: &Tri<Instant>, raw: &[u8], index: usize) -> String {
    let ms = match received_at {
        Tri::Present(t) => (t.total_ns() / 1_000_000) as u64 & 0xffff_ffff_ffff,
        Tri::Unknown | Tri::Absent => 0,
    };
    let mut input = raw.to_vec();
    input.extend_from_slice(&(index as u64).to_le_bytes());
    let h = sha256_hex(&input);
    let variant = u8::from_str_radix(&h[3..4], 16).unwrap_or(0) & 0x3 | 0x8;
    format!("{:08x}-{:04x}-7{}-{:x}{}-{}", ms >> 16, ms & 0xffff, &h[0..3], variant, &h[4..7], &h[7..19])
}

/// The envelope JSON for record `index` of a source unit whose bytes for that record are
/// `raw`. Validation happens later, at the same boundary as every other input.
pub fn envelope(a: &dyn Adapter, ctx: &Context, raw: &[u8], index: usize, rec: Record) -> Value {
    let identity = Identity {
        entity_id: rec.entity_id,
        kind: rec.kind.to_owned(),
        crosswalk: vec![SourceId { system: a.id().to_owned(), native_id: rec.native_id }],
    };
    let time = Time {
        observed_at: rec.observed_at,
        received_at: ctx.received_at.clone(),
        source_clock: rec.source_clock,
        valid_until: rec.valid_until,
    };
    let mut chain = vec![Hop { step: format!("decode:{}", a.id()), mapping_hash: mapping_hash(a) }];
    chain.extend(rec.derived);
    let mut v = json!({
        "spec_version": spec_version_for(!rec.detection.is_absent()),
        "source": {"system": a.id(), "schema_hash": schema_hash(a)},
        "mapping": {"id": format!("{}-to-pidgin", a.id()), "version": 1},
        "identity": identity,
        "time": time,
        "provenance": {"chain": chain},
        "releasability": ctx.marking.clone(),
        "payload": {"content_type": a.content_type(), "raw_b64": BASE64.encode(raw)},
    });
    // An absent originator stays absent, and validation quarantines it: never a default.
    if let Some(o) = tri(&rec.originator) {
        v["provenance"]["originator"] = o;
    }
    if let Some(space) = tri(&rec.space) {
        v["space"] = space;
    }
    if let Some(u) = tri(&rec.uncertainty) {
        v["uncertainty"] = u;
    }
    if let Some(d) = tri(&rec.detection) {
        v["detection"] = d;
    }
    if !rec.extensions.is_empty() {
        v["payload"]["extensions"] = json!(rec.extensions);
    }
    // serde_json maps are ordered, so the content bytes are deterministic.
    let content = serde_json::to_vec(&v).unwrap_or_default();
    v["record_id"] = Value::String(record_id(&ctx.received_at, &content, index));
    v
}

/// JSON for a tri-state value; `None` when absent.
pub fn tri<T: serde::Serialize>(t: &Tri<T>) -> Option<Value> {
    match t {
        Tri::Absent => None,
        other => serde_json::to_value(other).ok(),
    }
}

/// The extension at `pointer`, if the envelope carries one.
pub fn ext<'a>(env: &'a Envelope, pointer: &str) -> Option<&'a Value> {
    env.payload.extensions.get(pointer)
}

/// The ID `system` itself gave the entity. The crosswalk may also list other systems' IDs, in any
/// order, so an encoder reads its own here. More than one is an error: nothing says which to write.
pub fn native_id<'a>(env: &'a Envelope, system: &str) -> Result<&'a str, Reason> {
    let mut own = env.identity.crosswalk.iter().filter(|c| c.system == system);
    match (own.next(), own.next()) {
        (Some(id), None) => Ok(&id.native_id),
        (None, _) => Err(reason(ReasonCode::MissingRequired, "/identity/crosswalk", format!("no {system} entry"))),
        _ => Err(reason(ReasonCode::Duplicate, "/identity/crosswalk", format!("more than one {system} entry"))),
    }
}

/// A quarantine reason at a source path.
pub fn reason(code: ReasonCode, path: &str, detail: impl Into<String>) -> Reason {
    Reason { path: path.to_owned(), code, detail: detail.into() }
}
