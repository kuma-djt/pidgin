//! Egress to ZMeta (<https://github.com/JTC-byte/zmeta-spec>, release v1.1.27): one
//! `OBSERVATION_EVENT` per released envelope.
//!
//! Every feed Pidgin reads reports its own position under its own identity (a drone over
//! MAVLink, a CoT sender, an aircraft, a ship), so each record becomes an observation of
//! modality `NETWORK`, the form ZMeta's own ADS-B and AIS ingress adapters use. An observation
//! from a first hop has no ZMeta parent, so it carries no lineage and no confidence (contract
//! 4.8, 7.1); ZMeta's track projector makes the `STATE_EVENT` a map draws.
//!
//! The event ID is the record ID, itself a UUIDv7: one record, one event, the same on every
//! run. Only a known position becomes `payload.geo`, and only an altitude above the
//! ellipsoid becomes `geo.alt_m` (contract 6.2). Any other altitude makes the position the
//! declared 2-D form of the v1.1.0 lane, with the altitude kept in `features` beside its
//! reference. Pidgin does not know the source's clock, so `timing_quality` is ZMeta's own
//! degraded fallback (`UNKNOWN`, `UNSYNCED`), never a claim of sync.
//!
//! ZMeta has no field for security markings. The record's marking, every field marking, the
//! fields withheld at release and what ZMeta cannot tell apart (unknown or absent) travel in
//! `payload.extensions["vendor.pidgin.record"]`, as they are in the envelope.
//!
//! A record with no known position, or no time at all, is refused with a reason.
//! Deterministic: no clock, no randomness.

use pidgin_core::{Egress, Envelope, Instant, Reason, ReasonCode, Registry, Tri};
use serde_json::{Map, Value, json};

use crate::build::reason;
use crate::tak::{fraction_digits, unrepresented};
use crate::time::format_rfc3339_utc;
use crate::{Adapter, Context};

/// The ZMeta release this egress is written against and checked with in CI.
pub const RELEASE: &str = "v1.1.27";

/// The extension key that carries the record's markings and provenance.
pub const EXTENSION: &str = "vendor.pidgin.record";

/// ZMeta's degraded timing fallback for a source with no clock metadata
/// (`adapters/ingress/time_utils.py`, `DEFAULT_UNSYNCED_ERROR_MS`).
const UNSYNCED_ERROR_MS: u32 = 60_000;

/// What the operator declares about this node, as ZMeta's producer-authority policy reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// `source.producer`. Deployment policy names which producers may emit observations; the
    /// reference policy allows `packet-analyzer-*` among others.
    pub producer: String,
    /// `source.platform_id`: this node.
    pub platform_id: String,
}

pub type Sent = crate::Sent<Value>;

/// Every record of one source unit, in source order, through ingest, release and the ZMeta
/// mapping. Deterministic; never panics.
pub fn unit(
    adapter: &dyn Adapter,
    src: &[u8],
    ctx: &Context,
    reg: &Registry,
    egress: &Egress,
    target: &Target,
) -> Vec<Sent> {
    crate::egress(adapter, src, ctx, reg, egress, |env| event(env, target).map_err(|r| vec![r]))
}

/// The ZMeta event for one released envelope.
pub fn event(env: &Envelope, target: &Target) -> Result<Value, Reason> {
    let time = |t: Instant| {
        format_rfc3339_utc(t, fraction_digits(t.ns))
            .ok_or_else(|| reason(ReasonCode::OutOfRange, "/time", "time is past 9999"))
    };
    let ts = match (&env.time.observed_at, &env.time.received_at) {
        (Tri::Present(t), _) | (Tri::Unknown | Tri::Absent, Tri::Present(t)) => time(*t)?,
        (Tri::Unknown | Tri::Absent, Tri::Unknown | Tri::Absent) => {
            return Err(reason(ReasonCode::MissingRequired, "/time", "a ZMeta event needs a time"));
        }
    };
    let Tri::Present(space) = &env.space else {
        return Err(reason(ReasonCode::MissingRequired, "/space", "a ZMeta observation from Pidgin needs a position"));
    };
    let Tri::Present(pos) = &space.position else {
        return Err(reason(
            ReasonCode::MissingRequired,
            "/space/position",
            "a ZMeta observation needs a known position",
        ));
    };

    let mut features = Map::new();
    features.insert("protocol".into(), json!(env.source.system));
    features.insert("entity_id".into(), json!(env.identity.entity_id));
    features.insert("entity_kind".into(), json!(env.identity.kind));
    if let Tri::Present(v) = space.speed_mps {
        features.insert("ground_speed_mps".into(), json!(v));
    }
    if let Tri::Present(c) = &space.course {
        features.insert("course_deg".into(), json!(c.value_deg));
        features.insert("course_reference".into(), reference(&c.reference));
    }

    let mut geo = Map::new();
    geo.insert("lat".into(), json!(pos.lat_deg));
    geo.insert("lon".into(), json!(pos.lon_deg));
    let mut payload = Map::new();
    let version = match &space.altitude {
        Tri::Present(a) if a.reference == Tri::Present("HAE".into()) => {
            geo.insert("alt_m".into(), json!(a.value_m));
            "1.0"
        }
        other => {
            if let Tri::Present(a) = other {
                features.insert("altitude_m".into(), json!(a.value_m));
                features.insert("altitude_reference".into(), reference(&a.reference));
            }
            geo.insert("dimensionality".into(), json!("2D"));
            payload.insert("quality".into(), json!({"geo_status": "VERTICAL_UNAVAILABLE"}));
            "1.1.0"
        }
    };

    let (unknown, absent) = unrepresented(env);
    let mut record = Map::new();
    record.insert("record_id".into(), json!(env.record_id));
    record.insert("source".into(), json!(env.source.system));
    record.insert("marking".into(), json!(env.releasability));
    for (key, list) in [("unknown", unknown), ("absent", absent)] {
        if !list.is_empty() {
            record.insert(key.into(), json!(list));
        }
    }
    if !env.field_markings.is_empty() {
        record.insert("field_markings".into(), json!(env.field_markings));
    }
    if !env.withheld.is_empty() {
        record.insert("withheld".into(), json!(env.withheld));
    }

    payload.insert("modality".into(), json!("NETWORK"));
    payload.insert("features".into(), Value::Object(features));
    payload.insert("geo".into(), Value::Object(geo));
    payload.insert(
        "timing_quality".into(),
        json!({"time_source": "UNKNOWN", "sync_state": "UNSYNCED", "est_error_ms": UNSYNCED_ERROR_MS, "last_sync_ts": ts}),
    );
    payload.insert("extensions".into(), json!({ EXTENSION: record }));

    let mut header = json!({
        "event_id": env.record_id,
        "event_type": "OBSERVATION_EVENT",
        "event_subtype": "NETWORK",
        "ts": ts,
    });
    if let Tri::Present(t) = env.time.received_at {
        header["t_receive"] = json!(time(t)?);
    }
    Ok(json!({
        "zmeta_version": version,
        "event": header,
        "source": {"platform_id": target.platform_id, "node_role": "EDGE", "producer": target.producer},
        "profile": "H",
        "payload": payload,
    }))
}

/// A declared reference, or `"unknown"` when the source did not say which.
fn reference(r: &Tri<String>) -> Value {
    match r {
        Tri::Present(s) => json!(s),
        Tri::Unknown | Tri::Absent => json!("unknown"),
    }
}
