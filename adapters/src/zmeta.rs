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
//! A detection (an `observation` with a `detection` group) becomes an observation of its own
//! modality, RF, ACOUSTIC or EO, its `geo` the target's position when known and otherwise the
//! sensor's (`features.geo_of` says which), a true bearing as ZMeta's canonical `bearing` and any
//! other beside its reference in `features`. A bearing from the sensor's front with the sensor's
//! true heading is turned to true for the canonical `bearing`, and the measured angle stays in
//! `features`. RF needs a bandwidth: one the record does not hold is
//! written 0, ZMeta's own "not measured" (as its Kraken adapter writes it), and the extension
//! names it. Each class becomes a `CLASSIFICATION` inference based on that observation, with an
//! event ID derived from the record ID and the class's place, so a rerun gives the same IDs.
//! ZMeta's reference policy lets an edge node and an analyser producer emit observations only,
//! so a classification is sent as node role `GATEWAY` from producer `detector-pidgin`, which the
//! policy allows to classify. ZMeta has no radar, seismic or other observation, and needs an IR
//! band Pidgin does not carry: those detections are refused, named.
//!
//! A record with no known position, or no time at all, is refused with a reason.
//! Deterministic: no clock, no randomness.

use pidgin_core::envelope::{Altitude, Detection, Position};
use pidgin_core::{Egress, Envelope, Instant, Reason, ReasonCode, Registry, Tri};
use serde_json::{Map, Value, json};

use crate::build::reason;
use crate::tak::{fraction_digits, provenance};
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

/// The node role and producer a classification is sent as: the pair ZMeta's reference policy
/// allows to emit `INFERENCE_EVENT`s (an `EDGE` node and an analyser producer may not).
pub const CLASSIFIER_ROLE: &str = "GATEWAY";
pub const CLASSIFIER_PRODUCER: &str = "detector-pidgin";

/// `quality.heading_source` for a bearing turned to true by the record's
/// `detection.sensor.heading`: the heading came from the sensor's own report.
const HEADING_SOURCE: &str = "SENSOR_REPORTED";

/// A record's ZMeta output: one event, or for a classified detection an array of its
/// observation and then one classification per class.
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
    let t_receive = match env.time.received_at {
        Tri::Present(t) => Some(time(t)?),
        Tri::Unknown | Tri::Absent => None,
    };
    let header = |id: &str, kind: &str, subtype: &str| {
        let mut h = json!({"event_id": id, "event_type": kind, "event_subtype": subtype, "ts": ts});
        if let Some(t) = &t_receive {
            h["t_receive"] = json!(t);
        }
        h
    };
    let timing = json!({"time_source": "UNKNOWN", "sync_state": "UNSYNCED", "est_error_ms": UNSYNCED_ERROR_MS, "last_sync_ts": ts});
    let mut features = Map::new();
    features.insert("protocol".into(), json!(env.source.system));
    features.insert("entity_id".into(), json!(env.identity.entity_id));
    features.insert("entity_kind".into(), json!(env.identity.kind));
    let mut payload = Map::new();
    let mut record = provenance(env);
    if let (Tri::Present(d), "observation") = (&env.detection, env.identity.kind.as_str()) {
        let subtype = detection(env, d, &mut features, &mut payload, &mut record)?;
        // ZMeta's classification needs a confidence: a class with none is not sent as one, and
        // the observation names its confidence unknown or absent, as the record has it.
        let classes: Vec<_> = match &d.classes {
            Tri::Present(c) => c.iter().enumerate().collect(),
            Tri::Unknown | Tri::Absent => vec![],
        };
        for (i, c) in &classes {
            let state = match c.confidence {
                Tri::Present(_) => continue,
                Tri::Unknown => "unknown",
                Tri::Absent => "absent",
            };
            name(&mut record, state, format!("/detection/classes/{i}/confidence"));
        }
        payload.insert("modality".into(), json!(subtype));
        payload.insert("features".into(), Value::Object(features));
        payload.insert("timing_quality".into(), timing.clone());
        payload.insert("extensions".into(), json!({ EXTENSION: record }));
        let observation = json!({
            "zmeta_version": "1.1.0",
            "event": header(&env.record_id, "OBSERVATION_EVENT", subtype),
            "source": {"platform_id": target.platform_id, "node_role": "EDGE", "producer": target.producer},
            "profile": "H",
            "payload": payload,
        });
        let model = match &d.classifier {
            Tri::Present(c) => json!({"name": c.name, "version": match &c.version {
                Tri::Present(v) => v.as_str(),
                Tri::Unknown | Tri::Absent => "unspecified",
            }}),
            // The sensor classified it, and names no model of its own.
            Tri::Unknown | Tri::Absent => json!({"name": format!("sensor {}", sensor_id(d)), "version": "unspecified"}),
        };
        let mut events = vec![observation];
        for (i, c) in classes {
            let Tri::Present(confidence) = c.confidence else { continue };
            let id = derived_id(&env.record_id, i);
            let mut claim = json!({"class": c.label});
            if let Tri::Present(t) = &c.taxonomy {
                claim["source_taxonomy"] = json!(t);
            }
            let inference = json!({
                "zmeta_version": "1.1.0",
                "event": header(&id, "INFERENCE_EVENT", "CLASSIFICATION"),
                "source": {"platform_id": target.platform_id, "node_role": CLASSIFIER_ROLE, "producer": CLASSIFIER_PRODUCER},
                "profile": "H",
                "payload": {"inference_type": "CLASSIFICATION", "claim": claim, "model": model, "based_on": [env.record_id],
                            "timing_quality": timing, "extensions": {EXTENSION: provenance(env)}},
                "confidence": confidence,
                "lineage": {"based_on": [env.record_id]},
            });
            events.push(inference);
        }
        return Ok(if events.len() == 1 { events.remove(0) } else { Value::Array(events) });
    }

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
    if let Tri::Present(v) = space.speed_mps {
        features.insert("ground_speed_mps".into(), json!(v));
    }
    if let Tri::Present(c) = &space.course {
        features.insert("course_deg".into(), json!(c.value_deg));
        features.insert("course_reference".into(), reference(&c.reference));
    }
    let version = geo(pos, &space.altitude, "", &mut features, &mut payload);
    payload.insert("modality".into(), json!("NETWORK"));
    payload.insert("features".into(), Value::Object(features));
    payload.insert("timing_quality".into(), timing);
    payload.insert("extensions".into(), json!({ EXTENSION: record }));
    Ok(json!({
        "zmeta_version": version,
        "event": header(&env.record_id, "OBSERVATION_EVENT", "NETWORK"),
        "source": {"platform_id": target.platform_id, "node_role": "EDGE", "producer": target.producer},
        "profile": "H",
        "payload": payload,
    }))
}

/// `payload.geo` for a position, and the ZMeta version it is written in. Only an altitude above
/// the ellipsoid becomes `alt_m`; any other makes the position 2-D, the altitude kept in
/// `features` beside its reference, under names that start with `prefix`.
fn geo(
    pos: &Position,
    altitude: &Tri<Altitude>,
    prefix: &str,
    features: &mut Map<String, Value>,
    payload: &mut Map<String, Value>,
) -> &'static str {
    let mut geo = Map::new();
    geo.insert("lat".into(), json!(pos.lat_deg));
    geo.insert("lon".into(), json!(pos.lon_deg));
    let version = match altitude {
        Tri::Present(a) if a.reference == Tri::Present("HAE".into()) => {
            geo.insert("alt_m".into(), json!(a.value_m));
            "1.0"
        }
        other => {
            if let Tri::Present(a) = other {
                features.insert(format!("{prefix}altitude_m"), json!(a.value_m));
                features.insert(format!("{prefix}altitude_reference"), reference(&a.reference));
            }
            geo.insert("dimensionality".into(), json!("2D"));
            payload.insert("quality".into(), json!({"geo_status": "VERTICAL_UNAVAILABLE"}));
            "1.1.0"
        }
    };
    payload.insert("geo".into(), Value::Object(geo));
    version
}

/// A detection's observation: its `geo`, bearing, range and the features its modality needs.
/// Returns the ZMeta modality, or why ZMeta cannot hold it.
fn detection(
    env: &Envelope,
    d: &Detection,
    features: &mut Map<String, Value>,
    payload: &mut Map<String, Value>,
    record: &mut Map<String, Value>,
) -> Result<&'static str, Reason> {
    let modality = match &d.modality {
        Tri::Present(m) => m.as_str(),
        Tri::Unknown | Tri::Absent => "unknown",
    };
    let subtype = match modality {
        "rf" => "RF",
        "acoustic" => "ACOUSTIC",
        "eo" => "EO",
        "ir" => {
            return Err(reason(
                ReasonCode::NotAllowedValue,
                "/detection/modality",
                "a ZMeta IR observation needs a band, which the record does not carry",
            ));
        }
        "unknown" => {
            return Err(reason(
                ReasonCode::NotAllowedValue,
                "/detection/modality",
                "a ZMeta observation names its modality, and this detection's is unknown",
            ));
        }
        other => {
            return Err(reason(
                ReasonCode::NotAllowedValue,
                "/detection/modality",
                format!("ZMeta {RELEASE} has no observation for modality {other}"),
            ));
        }
    };
    let sensor = match &d.sensor {
        Tri::Present(s) => Some(s),
        Tri::Unknown | Tri::Absent => None,
    };
    let target = match &env.space {
        Tri::Present(s) => match &s.position {
            Tri::Present(p) => Some((p, &s.altitude)),
            Tri::Unknown | Tri::Absent => None,
        },
        Tri::Unknown | Tri::Absent => None,
    };
    let at_sensor = sensor.and_then(|s| match &s.position {
        Tri::Present(p) => Some((p, &s.altitude, s.position_source == Tri::Present("configured".into()))),
        Tri::Unknown | Tri::Absent => None,
    });
    match (target, at_sensor) {
        (Some((pos, alt)), _) => {
            features.insert("geo_of".into(), json!("target"));
            geo(pos, alt, "", features, payload);
        }
        (None, Some((pos, alt, configured))) => {
            features.insert("geo_of".into(), json!("sensor"));
            geo(pos, alt, "", features, payload);
            if configured {
                payload.insert("quality".into(), json!({"geo_status": "CONFIGURED"}));
            }
        }
        (None, None) => {
            return Err(reason(
                ReasonCode::MissingRequired,
                "/detection/sensor/position",
                "a ZMeta observation needs a position: the target's or the sensor's",
            ));
        }
    }
    if let Tri::Present(b) = &d.bearing {
        let azimuth = crate::tak::true_azimuth(d);
        if let Some((az, turned)) = azimuth {
            let mut bearing = json!({"az_deg": az, "frame": "TRUE_NORTH"});
            if let Tri::Present(e) = b.elevation_deg {
                bearing["el_deg"] = json!(e);
            }
            payload.insert("bearing".into(), bearing);
            let quality = payload.entry("quality").or_insert_with(|| json!({}));
            quality["bearing_frame"] = json!("TRUE_NORTH");
            if turned {
                // The angle the sensor measured stays beside the one turned by its heading.
                quality["heading_source"] = json!(HEADING_SOURCE);
                features.insert("bearing_deg".into(), json!(b.azimuth_deg));
                features.insert("bearing_reference".into(), reference(&b.reference));
            }
        }
        if azimuth.is_none() {
            features.insert("bearing_deg".into(), json!(b.azimuth_deg));
            features.insert("bearing_reference".into(), reference(&b.reference));
            if let Tri::Present(e) = b.elevation_deg {
                features.insert("bearing_elevation_deg".into(), json!(e));
            }
        }
        if let Tri::Present(e) = &b.error {
            features.insert("bearing_error_deg".into(), json!(e.value_deg));
            features.insert("bearing_error_metric".into(), reference(&e.metric));
        }
    }
    if let Tri::Present(r) = &d.range {
        features.insert("range_m".into(), json!(r.value_m));
        if let Tri::Present(e) = &r.error {
            features.insert("range_error_m".into(), json!(e.value_m));
            features.insert("range_error_metric".into(), reference(&e.metric));
        }
    }
    let signal = match &d.signal {
        Tri::Present(s) => Some(s),
        Tri::Unknown | Tri::Absent => None,
    };
    let freq = signal.and_then(|s| match s.center_freq_hz {
        Tri::Present(f) => Some(f),
        Tri::Unknown | Tri::Absent => None,
    });
    let level = signal.and_then(|s| match &s.level {
        Tri::Present(l) => Some((
            l.value_db,
            match &l.reference {
                Tri::Present(r) => r.as_str(),
                Tri::Unknown | Tri::Absent => "unknown",
            },
        )),
        Tri::Unknown | Tri::Absent => None,
    });
    let need = |what: &str, path: &str| {
        reason(ReasonCode::MissingRequired, path, format!("a ZMeta {subtype} observation needs {what}"))
    };
    match subtype {
        "RF" => {
            features.insert(
                "center_freq_hz".into(),
                json!(freq.ok_or_else(|| need("a centre frequency", "/detection/signal/center_freq_hz"))?),
            );
            let bandwidth = signal.map_or(&Tri::Absent, |s| &s.bandwidth_hz);
            features.insert(
                "bandwidth_hz".into(),
                json!(match bandwidth {
                    Tri::Present(b) => *b,
                    // ZMeta's "not measured"; the record says which it was.
                    Tri::Unknown | Tri::Absent => {
                        let state = if matches!(bandwidth, Tri::Unknown) { "unknown" } else { "absent" };
                        name(record, state, "/detection/signal/bandwidth_hz".into());
                        0.0
                    }
                }),
            );
            let (db, r) = level.ok_or_else(|| need("a power", "/detection/signal/level"))?;
            let power_reference = match r {
                "dBm" => "DBM_ABSOLUTE",
                "dBFS" => "DBFS",
                "relative" => "DB_RELATIVE",
                _ => return Err(need("a power in dBm, dBFS or relative dB", "/detection/signal/level/reference")),
            };
            features.insert("power_dbm".into(), json!(db));
            features.insert("power_reference".into(), json!(power_reference));
        }
        "ACOUSTIC" => {
            features.insert(
                "center_freq_hz".into(),
                json!(freq.ok_or_else(|| need("a dominant frequency", "/detection/signal/center_freq_hz"))?),
            );
            let (db, r) = level.ok_or_else(|| need("a sound level", "/detection/signal/level"))?;
            let level_reference = match r {
                "dB_SPL_20uPa" => "SPL_RE_20UPA",
                "dB_re_1uPa" => "SPL_RE_1UPA",
                "dBFS" => "DBFS",
                "relative" => "DB_RELATIVE",
                _ => return Err(need("a sound level against a stated reference", "/detection/signal/level/reference")),
            };
            features.insert("spl_db".into(), json!(db));
            features.insert("level_reference".into(), json!(level_reference));
        }
        _ => {}
    }
    Ok(subtype)
}

/// Adds `pointer` to the record's list of what is `state` (unknown or absent).
fn name(record: &mut Map<String, Value>, state: &str, pointer: String) {
    if let Value::Array(l) = record.entry(state).or_insert_with(|| json!([])) {
        l.push(json!(pointer));
    }
}

fn sensor_id(d: &Detection) -> &str {
    match &d.sensor {
        Tri::Present(s) => match &s.id {
            Tri::Present(id) => id,
            Tri::Unknown | Tri::Absent => "unknown",
        },
        Tri::Unknown | Tri::Absent => "unknown",
    }
}

/// The event ID of a record's `n`th classification: the record ID (a UUIDv7) with its last
/// twelve hex digits, the random part, replaced by a hash of the record ID and `n`, so it keeps
/// the record's time order, is a valid UUIDv7, and is the same on every run.
fn derived_id(record_id: &str, n: usize) -> String {
    let hash = pidgin_core::sha256_hex(format!("{record_id}/classification/{n}").as_bytes());
    format!("{}{}", &record_id[..record_id.len() - 12], &hash[..12])
}

/// A declared reference, or `"unknown"` when the source did not say which.
fn reference(r: &Tri<String>) -> Value {
    match r {
        Tri::Present(s) => json!(s),
        Tri::Unknown | Tri::Absent => json!("unknown"),
    }
}
