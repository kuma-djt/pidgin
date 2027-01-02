//! Adapters from public formats into the Pidgin envelope, and back.
//!
//! Each adapter decodes one source unit (an NMEA message, a CoT event, a readsb
//! `aircraft.json` document, an ASTERIX data block, a KLV packet) into envelope JSON, which then passes the
//! same boundary validation as any other input ([`pidgin_core::Envelope::from_value`]). Its
//! encoder rebuilds the source unit from validated envelopes alone: never from
//! `payload.raw_b64`. [`roundtrip::run`] compares the two and names every difference.
//!
//! Every adapter declares, field by field, what a missing, null, empty or sentinel source
//! value means ([`fields::FieldRule`]). Nothing defaults silently.
//!
//! Deterministic like the core: no clock, no randomness, ordered maps only.

#![forbid(unsafe_code)]

pub mod adsb;
pub mod ais;
mod asterix;
pub mod batear;
pub mod bits;
pub mod build;
pub mod cat048;
pub mod cat062;
pub mod cot;
pub mod derive;
pub mod ditto;
pub mod fields;
pub mod geoid;
pub mod klv;
pub mod krakensdr;
pub mod learn;
pub mod mapped;
pub mod mavlink;
mod mavlink_messages;
pub mod meshcore;
pub mod meshtastic;
pub mod proto;
pub mod remoteid;
pub mod roundtrip;
pub mod sapient;
pub mod sites;
pub mod st0102;
pub mod tak;
pub mod time;
pub mod uid;
pub mod velocity;
pub mod volanti;
pub mod zmeta;

use pidgin_core::declaration::MappingId;
use pidgin_core::{Egress, Envelope, Instant, Outcome, Reason, Registry, Release, Tri, release, sha256_hex};
use serde::Serialize;
use serde_json::Value;

pub use fields::{FieldRule, Means, Special, Target};
pub use roundtrip::{Difference, Report, RoundTrip, Rounded, encode_reporting, run};

/// A public document an adapter is built from.
#[derive(Debug, Clone, Copy)]
pub struct PublicSpec {
    pub title: &'static str,
    pub url: &'static str,
}

/// What the ingest layer knows that the source unit does not carry.
#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    /// When this node received the source unit. The transport knows this; the adapter never
    /// reads a clock. Unknown when the transport cannot say.
    pub received_at: Tri<Instant>,
    /// The releasability marking the ingest layer applies. Checked against the registry like
    /// any other marking.
    pub marking: Value,
    /// How the operator's registry scheme writes MISB ST 0102 markings, for KLV packets that
    /// carry their own. Optional; without it those packets are quarantined.
    pub st0102: Option<st0102::Table>,
    /// Where the operator says each fixed sensor stands, for feeds that never report it.
    /// Optional; a sensor with no entry has no position.
    pub sensor_sites: sites::Sites,
    /// Each MAVLink sender's clock, from the SYSTEM_TIME frames earlier in the feed. The
    /// transport reads every unit into it, in order, before decoding the unit; never configured.
    pub mavlink_clocks: mavlink::Clocks,
    /// What each SAPIENT node has said about itself in the feed so far (its type and
    /// location). Read like the clocks; never configured.
    pub sapient_nodes: sapient::Nodes,
    /// Each ship's name, from the AIS static messages in the feed so far. Read like the
    /// clocks; never configured.
    pub ais_names: ais::Names,
}

impl Context {
    /// `{"received_at": {"s": .., "ns": ..} | {"$unknown": true}, "marking": {...}, "st0102": {...},
    /// "sensor_sites": {...}}`, the last two optional ([`st0102::Table`], [`sites::Sites`]).
    pub fn from_json(bytes: &[u8]) -> Result<Context, String> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let obj = v.as_object().ok_or("context must be an object")?;
        if let Some(k) =
            obj.keys().find(|k| !matches!(k.as_str(), "received_at" | "marking" | "st0102" | "sensor_sites"))
        {
            return Err(format!("context key {k:?} is not defined"));
        }
        let received_at = match obj.get("received_at") {
            None => return Err("received_at is required (it may be {\"$unknown\": true})".into()),
            Some(t) if t == &serde_json::json!({"$unknown": true}) => Tri::Unknown,
            Some(t) => {
                let s = t.get("s").and_then(Value::as_u64);
                let ns = t.get("ns").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
                match (s, ns, t.as_object().map(|o| o.len())) {
                    (Some(s), Some(ns), Some(2)) => {
                        Tri::Present(Instant::new(s, ns).ok_or("received_at is out of range")?)
                    }
                    _ => return Err("received_at must be {\"s\": int, \"ns\": int}".into()),
                }
            }
        };
        let marking = obj.get("marking").cloned().ok_or("marking is required")?;
        let st0102 = match obj.get("st0102") {
            None => None,
            Some(t) => Some(serde_json::from_value(t.clone()).map_err(|e| format!("st0102: {e}"))?),
        };
        let sensor_sites = match obj.get("sensor_sites") {
            None => sites::Sites::default(),
            Some(s) => serde_json::from_value(s.clone()).map_err(|e| format!("sensor_sites: {e}"))?,
        };
        Ok(Context {
            received_at,
            marking,
            st0102,
            sensor_sites,
            mavlink_clocks: mavlink::Clocks::default(),
            sapient_nodes: sapient::Nodes::default(),
            ais_names: ais::Names::default(),
        })
    }

    /// Read one source unit, in feed order, into the state later units are decoded against:
    /// the MAVLink clocks, the SAPIENT nodes and the ships' names. Call it before decoding the unit.
    pub fn read(&mut self, unit: &[u8]) {
        self.mavlink_clocks.read(unit);
        self.sapient_nodes.read(unit);
        self.ais_names.read(unit);
    }
}

/// One unit decoded from a source document: an envelope to admit, or a part of the document
/// quarantined on its own (one bad aircraft in an `aircraft.json` document, one bad record in
/// an ASTERIX data block). The rest of the document still goes on.
#[derive(Debug, Clone, PartialEq)]
pub enum Decoded {
    Envelope(Value),
    /// `raw` is the unit's exact bytes as they appear in the document, so triage can fix them
    /// in place and run the document again. Every reason's path is under the unit's pointer.
    Quarantined {
        raw: Vec<u8>,
        reasons: Vec<Reason>,
    },
}

/// One public format.
pub trait Adapter: Sync {
    /// Short name: the envelope's `source.system` and the fixture folder name.
    fn id(&self) -> &str;
    /// Media type of the source unit, carried in `payload.content_type`.
    fn content_type(&self) -> &str;
    /// The public documents this adapter follows.
    fn public_specs(&self) -> &[PublicSpec];
    /// The mapping declaration in the spec format, as committed in `adapters/declarations/`.
    fn declaration(&self) -> &[u8];
    /// Every source field and what its missing, null, empty and sentinel values mean.
    fn fields(&self) -> &[FieldRule];
    /// `sha256:<hex>` of the source schema the mapping was built against: the rendered field
    /// table. Changes whenever a field rule changes.
    fn schema_hash(&self) -> String {
        format!("sha256:{}", sha256_hex(fields::render(self.id(), self.public_specs(), self.fields()).as_bytes()))
    }
    /// The mapping each envelope names.
    fn mapping(&self) -> MappingId {
        MappingId { id: format!("{}-to-pidgin", self.id()), version: 1 }
    }
    /// Decode one source unit into envelope JSON values, not yet validated, one per record.
    /// A record that is bad on its own is [`Decoded::Quarantined`] and the others still
    /// decode. `Err` quarantines the whole unit: only when no record can be read safely (not
    /// the format at all, framing broken, a document-level field bad). Never a panic.
    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>>;
    /// Rebuild the source unit from validated envelopes only.
    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>>;
    /// Every field of a source unit as `(source pointer, value text)`, in source order.
    /// The round trip compares these to count and name differences.
    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>>;
}

/// Every adapter this crate ships, sorted by id.
pub fn all() -> &'static [&'static dyn Adapter] {
    &[
        &adsb::Adsb,
        &ais::Ais,
        &batear::GATEWAY,
        &batear::WIRED,
        &cat048::Cat048,
        &cat062::Cat062,
        &cot::Cot,
        &klv::Klv,
        &krakensdr::Krakensdr,
        &mavlink::Mavlink,
        &meshcore::Meshcore,
        &meshtastic::Meshtastic,
        &sapient::Sapient,
        &remoteid::Remoteid,
        &volanti::Volanti,
    ]
}

pub fn by_id(id: &str) -> Option<&'static dyn Adapter> {
    all().iter().copied().find(|a| a.id() == id)
}

/// What became of one record of a source unit on its way to a target. Every record ends in
/// exactly one of these, so records in = sent + quarantined + held + refused.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Sent<E> {
    /// Released and written as `event`.
    Sent { record_id: String, event: E },
    /// Rejected at ingest (decode or validation).
    Quarantined { reasons: Vec<Reason> },
    /// Not releasable to this partner.
    Held { record_id: String, reasons: Vec<Reason> },
    /// Released, but the target cannot carry it.
    Refused { record_id: String, reasons: Vec<Reason> },
}

/// Every record of one source unit, in source order, through ingest, release toward one
/// partner, and `map` into the target's form. Deterministic; never panics.
pub fn egress<E>(
    adapter: &dyn Adapter,
    src: &[u8],
    ctx: &Context,
    reg: &Registry,
    egress: &Egress,
    map: impl Fn(&Envelope) -> Result<E, Vec<Reason>>,
) -> Vec<Sent<E>> {
    run(adapter, src, ctx, reg)
        .outcomes
        .into_iter()
        .map(|outcome| match outcome {
            Outcome::Quarantined { reasons, .. } => Sent::Quarantined { reasons },
            Outcome::Accepted { envelope, .. } => {
                let record_id = envelope.record_id.clone();
                match release(&envelope, reg, egress) {
                    Release::Held { reasons } => Sent::Held { record_id, reasons },
                    Release::Released { envelope, .. } => match map(&envelope) {
                        Ok(event) => Sent::Sent { record_id, event },
                        Err(reasons) => Sent::Refused { record_id, reasons },
                    },
                }
            }
        })
        .collect()
}
