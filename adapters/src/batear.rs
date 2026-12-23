//! Batear, the low-cost acoustic drone detector: one status payload, the flat JSON object its
//! firmware publishes over MQTT, as two adapters, one per path the alert takes.
//!
//! - `batear`: a detector's alert heard over LoRa by a gateway, which publishes it on
//!   `batear/det/<XX>/status` (and again, with its mesh counters, on its own
//!   `batear/nodes/<id>/status`). The detector sent its level as dBFS + 96.
//! - `batear-wired`: a wired detector's own status on `batear/nodes/<id>/status`, with or without
//!   its SD recorder, or the same detector's HTTP `/api/status`. It writes its level as
//!   dBFS + 120, and its harmonic confidence.
//!
//! One source unit is one payload. Only an alarm is a detection: a heartbeat (which repeats the
//! standing alarm with no audio fields), a clear, and the `state` topic (which names its detector
//! only in the topic) are quarantined with their reason. Each alarm becomes an `observation`:
//! modality acoustic, the detector (`batear:<detector_id>`) as the sensor at the site the operator
//! declares in `sensor_sites`, the fundamental's frequency (FFT bin times 15.625 Hz, the
//! firmware's 16 kHz over 1024 points) and the frame level in dBFS, truncated to a whole decibel
//! by the firmware, so the true level is up to 1 dB above it.
//!
//! Batear's `timestamp` is the publisher's uptime in seconds, not a time of day, so the record's
//! observation time is unknown and its received time is when Pidgin got it. Every other key is
//! carried as-is. A key Batear's firmware does not write is quarantined, never dropped. The
//! payload is rebuilt with the firmware's key order and number formats, so a payload Batear
//! wrote comes back byte for byte; whitespace or another order is a named difference.

use std::collections::BTreeMap;
use std::fmt;

use pidgin_core::envelope::{Class, Classifier, Detection, Level, Signal};
use pidgin_core::{Envelope, Reason, ReasonCode, Tri};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;

use crate::build::{self, Record, reason};
use crate::fields::{self, FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

/// Which path the payload took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// Over LoRa, published by a gateway.
    Gateway,
    /// From a wired detector itself.
    Wired,
}

pub struct Batear(pub Path);

pub const GATEWAY: Batear = Batear(Path::Gateway);
pub const WIRED: Batear = Batear(Path::Wired);

const GATEWAY_SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "Batear mqtt_task.cpp: the gateway's detector status payload and the bridge's copy with mesh counters",
        url: "https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/mqtt_task.cpp#L583-L650",
    },
    PublicSpec {
        title: "Batear lora_crypto.h: the LoRa packet and lora_rms_to_db, the level as dBFS + 96",
        url: "https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/lora_crypto.h#L226-L234",
    },
    PublicSpec {
        title: "Batear audio_processor.h: 16 kHz, 1024-point FFT, 15.625 Hz a bin",
        url: "https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/audio_processor.h#L18-L20",
    },
];

const WIRED_SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "Batear eth_mqtt_task.cpp: a wired detector's status payload, and rms_to_db, the level as dBFS + 120",
        url: "https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/eth_mqtt_task.cpp#L495-L642",
    },
    PublicSpec {
        title: "Batear http_api.cpp: GET /api/status",
        url: "https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/http_api.cpp#L140-L168",
    },
    PublicSpec {
        title: "Batear audio_processor.h: 16 kHz, 1024-point FFT, 15.625 Hz a bin",
        url: "https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/audio_processor.h#L18-L20",
    },
];

/// `AUDIO_PROC_BIN_HZ`: 16000 / 1024.
const BIN_HZ: f64 = 15.625;
const TAXONOMY: &str = "Batear";

/// How the firmware writes a key's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bool,
    Text,
    /// `%u`, `%lld`, `%lu`.
    Int,
    /// `%.Nf`.
    Fixed(usize),
}

/// Every key each path writes, in the firmware's order, and how.
const GATEWAY_KEYS: &[(&str, Kind)] = &[
    ("drone_detected", Kind::Bool),
    ("event", Kind::Text),
    ("detector_id", Kind::Int),
    ("rssi", Kind::Fixed(0)),
    ("snr", Kind::Fixed(1)),
    ("rms_db", Kind::Int),
    ("f0_bin", Kind::Int),
    ("boot", Kind::Int),
    ("seq", Kind::Int),
    ("battery_v", Kind::Fixed(2)),
    ("fw_version", Kind::Text),
    ("uptime_min", Kind::Int),
    ("free_heap_kb", Kind::Int),
    ("tx_fails", Kind::Int),
    ("flags", Kind::Int),
    ("bridge", Kind::Text),
    ("timestamp", Kind::Int),
    ("mesh_relayed", Kind::Int),
    ("mesh_dups", Kind::Int),
    ("mesh_suppressed", Kind::Int),
    ("mesh_rate_limited", Kind::Int),
];

const WIRED_KEYS: &[(&str, Kind)] = &[
    ("drone_detected", Kind::Bool),
    ("detector_id", Kind::Int),
    ("rms_db", Kind::Int),
    ("f0_bin", Kind::Int),
    ("seq", Kind::Int),
    ("confidence", Kind::Fixed(4)),
    ("timestamp", Kind::Int),
    ("tf_used_mb", Kind::Int),
    ("tf_free_mb", Kind::Int),
    ("tf_recording", Kind::Bool),
    ("last_recording", Kind::Text),
];

const F0: FieldRule = FieldRule {
    pointer: "/f0_bin",
    target: Target::Primitive("detection.signal.frequency"),
    meaning: "The FFT bin of the harmonic fundamental, 15.625 Hz a bin (16 kHz, 1024 points): detection.signal.center_freq_hz is the bin times 15.625. The search band is 180 to 2400 Hz",
    specials: &[
        special("0", Means::Unknown, "no fundamental found"),
        special("255", Means::Unknown, "the firmware clamps a higher bin to 255"),
    ],
};
const DETECTOR: FieldRule = FieldRule {
    pointer: "/detector_id",
    target: Target::Primitive("identity.native_id"),
    meaning: "The detector's ID, 0 to 255. identity.entity_id and detection.sensor.id are batear:<ID>",
    specials: &[],
};
const TIMESTAMP: FieldRule = FieldRule {
    pointer: "/timestamp",
    target: Target::Passthrough,
    meaning: "Seconds since the publisher booted: not a time of day, so time.observed_at is unknown",
    specials: &[],
};
const fn carried(pointer: &'static str, meaning: &'static str) -> FieldRule {
    FieldRule { pointer, target: Target::Passthrough, meaning, specials: &[] }
}

const GATEWAY_FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/drone_detected",
        target: Target::Primitive("detection.classes"),
        meaning: "true on an alarm: the class label drone_detected, in taxonomy \"Batear\"",
        specials: &[special("false", Means::Rejected, "an alarm that says no drone: the payload contradicts itself")],
    },
    FieldRule {
        pointer: "/event",
        target: Target::Framing,
        meaning: "\"alarm\": the detector heard a drone",
        specials: &[
            special("heartbeat", Means::Rejected, "telemetry: it repeats a standing alarm with no audio fields"),
            special("clear", Means::Rejected, "the alarm ended: not a detection"),
        ],
    },
    DETECTOR,
    carried("/rssi", "The gateway's received LoRa signal strength, dBm, to a whole dBm"),
    carried("/snr", "The gateway's received LoRa signal-to-noise ratio, dB, to 0.1 dB"),
    FieldRule {
        pointer: "/rms_db",
        target: Target::Primitive("detection.signal.level"),
        meaning: "The Hann-windowed frame's RMS as dBFS + 96 (lora_rms_to_db), truncated to a whole dB: detection.signal.level is it minus 96, in dBFS, and the true level is up to 1 dB above",
        specials: &[special("0", Means::Unknown, "at or below -96 dBFS, or no signal: the byte's floor")],
    },
    F0,
    carried("/boot", "The detector's boot counter"),
    carried("/seq", "The detector's packet counter"),
    carried("/battery_v", "The detector's battery, volts, to 0.01 V"),
    FieldRule {
        pointer: "/fw_version",
        target: Target::Primitive("detection.classifier"),
        meaning: "The detector's firmware version, major.minor.patch: detection.classifier is Batear at this version",
        specials: &[],
    },
    carried("/uptime_min", "The detector's uptime, minutes"),
    carried("/free_heap_kb", "The detector's free heap, KiB"),
    carried("/tx_fails", "The detector's failed transmissions"),
    carried("/flags", "The detector's status flags"),
    carried("/bridge", "The gateway that heard the packet"),
    TIMESTAMP,
    FieldRule {
        pointer: "/mesh_relayed",
        target: Target::Passthrough,
        meaning: "On the bridge's own topic only: frames it relayed",
        specials: &[special("missing", Means::Absent, "the detector's topic carries no mesh counters")],
    },
    carried("/mesh_dups", "On the bridge's own topic only: copies of packets it had already taken"),
    carried("/mesh_suppressed", "On the bridge's own topic only: relays it cancelled because another bridge relayed"),
    carried("/mesh_rate_limited", "On the bridge's own topic only: relays its hourly budget dropped"),
];

const WIRED_FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/drone_detected",
        target: Target::Primitive("detection.classes"),
        meaning: "true on an alarm: the class label drone_detected, in taxonomy \"Batear\"",
        specials: &[special("false", Means::Rejected, "no drone: a clear, or the HTTP status between alarms")],
    },
    DETECTOR,
    FieldRule {
        pointer: "/rms_db",
        target: Target::Primitive("detection.signal.level"),
        meaning: "The Hann-windowed frame's RMS as dBFS + 120 (rms_to_db), truncated to a whole dB: detection.signal.level is it minus 120, in dBFS, and the true level is up to 1 dB above",
        specials: &[special("0", Means::Unknown, "at or below -120 dBFS, or no signal: the byte's floor")],
    },
    F0,
    FieldRule {
        pointer: "/seq",
        target: Target::Passthrough,
        meaning: "The detector's publish counter",
        specials: &[special("missing", Means::Absent, "the HTTP status has none")],
    },
    FieldRule {
        pointer: "/confidence",
        target: Target::Primitive("detection.classes"),
        meaning: "The harmonic detector's confidence at the alarm, 0 to 1, to 0.0001: the class's confidence. A heuristic of the harmonics' strength, not a calibrated probability",
        specials: &[],
    },
    TIMESTAMP,
    FieldRule {
        pointer: "/tf_used_mb",
        target: Target::Passthrough,
        meaning: "On a detector with an SD recorder only: MiB of recordings",
        specials: &[special("missing", Means::Absent, "no recorder")],
    },
    carried("/tf_free_mb", "On a detector with an SD recorder only: MiB free on the card"),
    carried("/tf_recording", "On a detector with an SD recorder only: whether it is recording now"),
    carried("/last_recording", "On a detector with an SD recorder only: the latest recording's file name"),
];

/// A flat JSON object, its keys in order. A key given twice is an error, never the last one.
struct Object(Vec<(String, Value)>);

impl<'de> serde::Deserialize<'de> for Object {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Object, D::Error> {
        struct Keys;
        impl<'de> Visitor<'de> for Keys {
            type Value = Object;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<Object, M::Error> {
                let mut out: Vec<(String, Value)> = Vec::new();
                while let Some((k, v)) = m.next_entry::<String, Value>()? {
                    if out.iter().any(|(seen, _)| *seen == k) {
                        return Err(serde::de::Error::custom(format!("key {k:?} is given twice")));
                    }
                    out.push((k, v));
                }
                Ok(Object(out))
            }
        }
        d.deserialize_map(Keys)
    }
}

/// One payload, every key checked against how the firmware writes it.
struct Payload(BTreeMap<String, Value>);

impl Batear {
    fn keys(&self) -> &'static [(&'static str, Kind)] {
        match self.0 {
            Path::Gateway => GATEWAY_KEYS,
            Path::Wired => WIRED_KEYS,
        }
    }

    /// The decibel offset of the path's `rms_db`.
    fn offset(&self) -> f64 {
        match self.0 {
            Path::Gateway => 96.0,
            Path::Wired => 120.0,
        }
    }

    fn parse(&self, src: &[u8]) -> Result<Payload, Vec<Reason>> {
        let fail = |code, path: &str, detail: String| Err(vec![reason(code, path, detail)]);
        let Object(pairs) = match serde_json::from_slice(src) {
            Ok(o) => o,
            Err(e) => return fail(ReasonCode::BadFormat, "", e.to_string()),
        };
        let mut out = BTreeMap::new();
        for (k, v) in pairs {
            let p = format!("/{k}");
            let Some((_, kind)) = self.keys().iter().find(|(name, _)| *name == k) else {
                let detail = match k.as_str() {
                    "state" => "the state topic names its detector only in the topic: not a detection".into(),
                    _ => format!("Batear's {} payload has no key {k:?}", self.id()),
                };
                return fail(ReasonCode::NotAllowedValue, &p, detail);
            };
            let fits = match kind {
                Kind::Bool => v.is_boolean(),
                Kind::Text => v.is_string(),
                Kind::Int => v.is_u64() || v.is_i64(),
                Kind::Fixed(_) => v.is_number(),
            };
            if !fits {
                return fail(ReasonCode::BadFormat, &p, format!("{v} is not how Batear writes {k}"));
            }
            out.insert(k, v);
        }
        for k in ["drone_detected", "detector_id"] {
            if !out.contains_key(k) {
                return fail(ReasonCode::MissingRequired, &format!("/{k}"), "every Batear status has it".into());
            }
        }
        Ok(Payload(out))
    }
}

impl Payload {
    fn int(&self, k: &str) -> Option<u64> {
        self.0.get(k).and_then(Value::as_u64)
    }
}

/// `v` as the firmware's `kind` writes it.
fn render(v: &Value, kind: Kind) -> String {
    match (kind, v.as_f64()) {
        (Kind::Fixed(n), Some(f)) => format!("{f:.n$}"),
        _ => v.to_string(),
    }
}

impl Adapter for Batear {
    fn id(&self) -> &'static str {
        match self.0 {
            Path::Gateway => "batear",
            Path::Wired => "batear-wired",
        }
    }
    fn content_type(&self) -> &'static str {
        "application/json"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        match self.0 {
            Path::Gateway => GATEWAY_SPECS,
            Path::Wired => WIRED_SPECS,
        }
    }
    fn declaration(&self) -> &'static [u8] {
        match self.0 {
            Path::Gateway => include_bytes!("../declarations/batear.json"),
            Path::Wired => include_bytes!("../declarations/batear-wired.json"),
        }
    }
    fn fields(&self) -> &'static [FieldRule] {
        match self.0 {
            Path::Gateway => GATEWAY_FIELDS,
            Path::Wired => WIRED_FIELDS,
        }
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let p = self.parse(src)?;
        let fail = |code, path: &str, detail: &str| Err(vec![reason(code, path, detail)]);
        let detected = p.0["drone_detected"] == Value::Bool(true);
        match p.0.get("event").and_then(Value::as_str) {
            None if self.0 == Path::Gateway => {
                return fail(ReasonCode::MissingRequired, "/event", "the gateway names every event");
            }
            Some("heartbeat") => {
                return fail(ReasonCode::NotAllowedValue, "/event", "a heartbeat: telemetry, with no audio fields");
            }
            Some("clear") => return fail(ReasonCode::NotAllowedValue, "/event", "a clear: the alarm ended"),
            Some("alarm") if !detected => {
                return fail(ReasonCode::NotAllowedValue, "/drone_detected", "an alarm that says no drone");
            }
            Some("alarm") | None => {}
            Some(other) => {
                return fail(
                    ReasonCode::NotAllowedValue,
                    "/event",
                    &format!("event {other:?} is not one Batear sends"),
                );
            }
        }
        if !detected {
            return fail(
                ReasonCode::NotAllowedValue,
                "/drone_detected",
                "no drone: a clear, or the status between alarms",
            );
        }
        let id = match p.int("detector_id") {
            Some(n) if n <= 255 => n,
            _ => return fail(ReasonCode::OutOfRange, "/detector_id", "a detector ID is 0 to 255"),
        };
        let level = match p.int("rms_db") {
            None if p.0.contains_key("rms_db") => {
                return fail(ReasonCode::OutOfRange, "/rms_db", "a whole number of dB, 0 to 255");
            }
            None => Tri::Absent,
            Some(0) => Tri::Unknown,
            Some(db) if db <= 255 => {
                Tri::Present(Level { value_db: db as f64 - self.offset(), reference: Tri::Present("dBFS".into()) })
            }
            Some(_) => return fail(ReasonCode::OutOfRange, "/rms_db", "a whole number of dB, 0 to 255"),
        };
        let frequency = match p.int("f0_bin") {
            None if p.0.contains_key("f0_bin") => {
                return fail(ReasonCode::OutOfRange, "/f0_bin", "an FFT bin is a whole number from 0");
            }
            None => Tri::Absent,
            Some(0 | 255) => Tri::Unknown,
            Some(bin) => Tri::Present(bin as f64 * BIN_HZ),
        };
        let confidence = match p.0.get("confidence").and_then(Value::as_f64) {
            Some(c) if (0.0..=1.0).contains(&c) => Tri::Present(c),
            Some(c) => return fail(ReasonCode::OutOfRange, "/confidence", &format!("{c} is not 0 to 1")),
            None => Tri::Absent,
        };
        let (level_unknown, frequency_unknown) = (matches!(level, Tri::Unknown), matches!(frequency, Tri::Unknown));
        let signal = if frequency.is_absent() && level.is_absent() {
            Tri::Absent
        } else {
            Tri::Present(Signal { center_freq_hz: frequency, bandwidth_hz: Tri::Absent, level })
        };
        let version = p.0.get("fw_version").and_then(Value::as_str).map(str::to_owned);
        let name = format!("batear:{id}");
        let detection = Detection {
            modality: Tri::Present("acoustic".into()),
            sensor: Tri::Present(ctx.sensor_sites.sensor(name.clone())),
            bearing: Tri::Absent,
            range: Tri::Absent,
            signal,
            classes: Tri::Present(vec![Class {
                label: "drone_detected".into(),
                taxonomy: Tri::Present(TAXONOMY.into()),
                confidence,
            }]),
            classifier: Tri::Present(Classifier {
                name: "Batear".into(),
                version: version.map_or(Tri::Absent, Tri::Present),
            }),
        };
        // A mapped key is carried too when its value says unknown, so the payload rebuilds as sent.
        let unknown = |k: &str| match k {
            "rms_db" => level_unknown,
            "f0_bin" => frequency_unknown,
            _ => false,
        };
        let mapped = |k: &str| {
            !unknown(k)
                && fields::rule_for(self.fields(), &format!("/{k}")).is_some_and(|r| r.target != Target::Passthrough)
        };
        let extensions = p.0.iter().filter(|(k, _)| !mapped(k)).map(|(k, v)| (format!("/{k}"), v.clone())).collect();
        let rec = Record {
            entity_id: name.clone(),
            kind: "observation",
            native_id: id.to_string(),
            observed_at: Tri::Unknown,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Absent,
            uncertainty: Tri::Absent,
            detection: Tri::Present(detection),
            derived: vec![],
            originator: Tri::Present(name),
            extensions,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a Batear payload is one envelope")]);
        };
        let err = |p: &str, detail: &str| vec![reason(ReasonCode::BadFormat, p, detail)];
        let Tri::Present(d) = &env.detection else { return Err(err("/detection", "a Batear alarm is a detection")) };
        let class = match &d.classes {
            Tri::Present(c) if c.len() == 1 && c[0].label == "drone_detected" => &c[0],
            _ => return Err(err("/detection/classes", "one class, drone_detected")),
        };
        let signal = match &d.signal {
            Tri::Present(s) => Some(s),
            _ => None,
        };
        let mut values: BTreeMap<&str, Value> = BTreeMap::from([("drone_detected", Value::Bool(true))]);
        if self.0 == Path::Gateway {
            values.insert("event", "alarm".into());
        }
        let id = env
            .identity
            .crosswalk
            .iter()
            .find(|c| c.system == self.id())
            .and_then(|c| c.native_id.parse::<u8>().ok())
            .ok_or_else(|| err("/identity/crosswalk", "a batear entry, 0 to 255"))?;
        values.insert("detector_id", id.into());
        match signal.map(|s| &s.level) {
            Some(Tri::Present(l)) => {
                if l.reference != Tri::Present("dBFS".to_string()) {
                    return Err(err("/detection/signal/level/reference", "dBFS, the only level Batear writes"));
                }
                let db = l.value_db + self.offset();
                if db.fract() != 0.0 || !(1.0..=255.0).contains(&db) {
                    return Err(err("/detection/signal/level", "a whole dB the payload's byte can hold"));
                }
                values.insert("rms_db", (db as u64).into());
            }
            Some(Tri::Unknown) => {
                values.insert("rms_db", 0.into());
            }
            Some(Tri::Absent) | None => {}
        }
        match signal.map(|s| &s.center_freq_hz) {
            Some(Tri::Present(hz)) => {
                let bin = hz / BIN_HZ;
                if bin.fract() != 0.0 || !(1.0..=254.0).contains(&bin) {
                    return Err(err(
                        "/detection/signal/center_freq_hz",
                        "a whole FFT bin of 15.625 Hz, 1 to 254 (0 and 255 mean unknown)",
                    ));
                }
                values.insert("f0_bin", (bin as u64).into());
            }
            Some(Tri::Unknown) => {
                values.insert("f0_bin", 0.into());
            }
            Some(Tri::Absent) | None => {}
        }
        if let Tri::Present(c) = class.confidence {
            values.insert("confidence", c.into());
        }
        if let Tri::Present(Classifier { version: Tri::Present(v), .. }) = &d.classifier {
            values.insert("fw_version", v.clone().into());
        }
        // An unknown level or pitch keeps the byte the firmware wrote for it (f0_bin may be 0 or
        // 255); a known one is the record's own value, never that byte.
        let unknown = |k: &str| match (k, signal) {
            ("rms_db", Some(s)) => s.level == Tri::Unknown,
            ("f0_bin", Some(s)) => s.center_freq_hz == Tri::Unknown,
            ("rms_db" | "f0_bin", None) => false,
            _ => true,
        };
        for (k, v) in &env.payload.extensions {
            let k = k.strip_prefix('/').unwrap_or(k);
            if unknown(k) {
                values.insert(k, v.clone());
            }
        }
        let mut out = String::from("{");
        for (k, kind) in self.keys() {
            if let Some(v) = values.remove(k) {
                if out.len() > 1 {
                    out.push(',');
                }
                out.push_str(&format!("\"{k}\":{}", render(&v, *kind)));
            }
        }
        if let Some(k) = values.keys().next() {
            return Err(err(&format!("/payload/extensions/~1{k}"), "not a key Batear writes"));
        }
        out.push('}');
        Ok(out.into_bytes())
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let p = self.parse(src)?;
        Ok(self.keys().iter().filter_map(|(k, _)| p.0.get(*k).map(|v| (format!("/{k}"), v.to_string()))).collect())
    }
}
