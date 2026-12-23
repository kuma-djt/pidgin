//! VolAnti, the acoustic drone sentry: one peer alert beacon, the 18-byte LoRa packet a unit
//! broadcasts when it raises an alert, as its firmware's `lora_proto.h` defines it.
//!
//! One source unit is one packet as it comes off the radio. The packet carries one message, "I
//! just raised an alert": the unit's ID, which of its four detector tiers raised it, the score at
//! the decision and the unit's own threshold. It carries no position, bearing, frequency, level
//! or time, so a record's sensor position comes only from the operator's `sensor_sites`, and its
//! time is when Pidgin received it.
//!
//! A drill (the TEST flag) and a link test are quarantined with their reason, never shown as a
//! drone; so is a relayed packet (hop not 0), which no VolAnti unit acts on. The checks run in
//! the firmware's own order (`lora_pkt_parse`): length, magic, CRC, version, hop.
//!
//! A unit sends each alert three times; receivers drop the repeats by unit, sequence number and
//! boot counter within 60 s. Pidgin is pass-through and keeps no state between packets, so each
//! copy heard becomes a record of its own, with the same fields.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Class, Classifier, Detection};
use pidgin_core::{Envelope, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Volanti;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "VolAnti lora_proto.h: the v0 peer alert beacon, byte by byte, and the parse verdicts",
        url: "https://github.com/agamrossen/volanti/blob/70f59bea2e2dd080e441d55092b13d50f7c6311c/firmware/sentry_node/main/lora_proto.h",
    },
    PublicSpec {
        title: "VolAnti lora_proto.c: lora_crc16, lora_pkt_build and lora_pkt_parse",
        url: "https://github.com/agamrossen/volanti/blob/70f59bea2e2dd080e441d55092b13d50f7c6311c/firmware/sentry_node/main/lora_proto.c",
    },
    PublicSpec {
        title: "VolAnti alert_ui.h: the alert tiers ALERT_TIER_V1, T2, T3 and T4",
        url: "https://github.com/agamrossen/volanti/blob/70f59bea2e2dd080e441d55092b13d50f7c6311c/firmware/sentry_node/main/alert_ui.h#L95-L99",
    },
];

/// `LORA_PKT_BYTES`, `LORA_MAGIC_0`, `LORA_MAGIC_1`, `LORA_PROTO_VER`.
const BYTES: usize = 18;
const MAGIC: [u8; 2] = [0x53, 0x4E];
const VERSION: u8 = 0;
/// `LORA_FLAG_TEST`, `LORA_FLAG_LINKREQ`, `LORA_FLAG_LINKACK`.
const TEST: u8 = 0x01;
const LINK: u8 = 0x06;
/// The tiers, by number, as the firmware names them.
const TIERS: [&str; 4] = ["V1", "T2", "T3", "T4"];
const TAXONOMY: &str = "VolAnti alert tier";

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/magic",
        target: Target::Framing,
        meaning: "Bytes 0-1: 0x53 0x4E, \"SN\"",
        specials: &[special("other", Means::Rejected, "not a VolAnti packet")],
    },
    FieldRule {
        pointer: "/crc",
        target: Target::Framing,
        meaning: "Bytes 16-17: CRC16-CCITT (FALSE: polynomial 0x1021, init 0xFFFF) over bytes 0-15, little-endian",
        specials: &[special("does not match", Means::Rejected, "corrupted on the air; the firmware drops it too")],
    },
    FieldRule {
        pointer: "/proto_ver",
        target: Target::Framing,
        meaning: "Byte 2: 0, the only version defined",
        specials: &[special("other", Means::Rejected, "a later layout, which v0 receivers drop")],
    },
    FieldRule {
        pointer: "/hop",
        target: Target::Framing,
        meaning: "Byte 7: 0. No v0 unit relays",
        specials: &[special("other", Means::Rejected, "relayed, or a fault: no VolAnti unit acts on it")],
    },
    FieldRule {
        pointer: "/flags",
        target: Target::Framing,
        meaning: "Byte 3: 0 on an alert. Bit 0 TEST, bit 1 LINK REQUEST, bit 2 LINK REPLY",
        specials: &[
            special("bit 0 set", Means::Rejected, "a drill: never shown as a drone"),
            special("bit 1 or 2 set", Means::Rejected, "a link test between two units: it carries no alert"),
            special("bits 3 to 7 set", Means::Rejected, "not defined in version 0"),
        ],
    },
    FieldRule {
        pointer: "/device_id",
        target: Target::Primitive("identity.native_id"),
        meaning: "Bytes 4-5: uint16, little-endian, the CRC16 of the unit's eFuse MAC, written N-%04X as the unit's screen shows it. identity.entity_id and detection.sensor.id are volanti:N-<ID>",
        specials: &[],
    },
    FieldRule {
        pointer: "/seq",
        target: Target::Passthrough,
        meaning: "Byte 6: the unit's alert counter, one more for each alert it raises, from 0 at every boot",
        specials: &[],
    },
    FieldRule {
        pointer: "/tier",
        target: Target::Primitive("detection.classes"),
        meaning: "Byte 8: the detector tier that raised the alert, 1 V1, 2 T2, 3 T3, 4 T4: the class label, in taxonomy \"VolAnti alert tier\"",
        specials: &[special("0, or 5 and over", Means::Rejected, "no tier: not an alert")],
    },
    FieldRule {
        pointer: "/epoch",
        target: Target::Passthrough,
        meaning: "Byte 9: the low byte of the unit's boot counter",
        specials: &[special("0", Means::Value, "also what an older unit sends, which has no boot counter")],
    },
    FieldRule {
        pointer: "/score_x100",
        target: Target::Passthrough,
        meaning: "Bytes 10-11: uint16, little-endian, the tier's score at the decision, times 100. A detector score in the unit's own units, not a probability, so never a confidence",
        specials: &[special("0", Means::Value, "not reported, as an older unit sends it: never read as a score of 0")],
    },
    FieldRule {
        pointer: "/thr1_milli",
        target: Target::Passthrough,
        meaning: "Bytes 12-13: uint16, little-endian, the unit's tier V1 threshold in thousandths",
        specials: &[special("0", Means::Value, "not reported, as an older unit sends it")],
    },
    FieldRule {
        pointer: "/reserved",
        target: Target::Passthrough,
        meaning: "Bytes 14-15: uint16, little-endian, 0 in version 0; carried as-is",
        specials: &[],
    },
];

/// One alert, as it was sent.
struct Alert {
    device_id: u16,
    seq: u8,
    tier: u8,
    epoch: u8,
    score_x100: u16,
    thr1_milli: u16,
    reserved: u16,
}

/// `lora_crc16`: CRC16-CCITT (FALSE).
fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |c, &b| {
        (0..8).fold(c ^ u16::from(b) << 8, |c, _| if c & 0x8000 != 0 { c << 1 ^ 0x1021 } else { c << 1 })
    })
}

fn le(src: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([src[at], src[at + 1]])
}

/// The packet, checked in `lora_pkt_parse`'s order, then refused unless it is an alert.
fn parse(src: &[u8]) -> Result<Alert, Vec<Reason>> {
    let fail = |code, path: &str, detail: String| Err(vec![reason(code, path, detail)]);
    if src.len() != BYTES {
        return fail(ReasonCode::BadFormat, "", format!("{} bytes; a VolAnti packet is 18", src.len()));
    }
    if src[..2] != MAGIC {
        return fail(ReasonCode::BadFormat, "/magic", format!("{:02x}{:02x}, not 534e", src[0], src[1]));
    }
    let crc = crc16(&src[..16]);
    if crc != le(src, 16) {
        return fail(ReasonCode::BadFormat, "/crc", format!("{:04x}; bytes 0-15 give {crc:04x}", le(src, 16)));
    }
    if src[2] != VERSION {
        return fail(ReasonCode::NotAllowedValue, "/proto_ver", format!("version {}; only 0 is defined", src[2]));
    }
    if src[7] != 0 {
        return fail(
            ReasonCode::NotAllowedValue,
            "/hop",
            format!("hop {}: relayed, and no VolAnti unit acts on it", src[7]),
        );
    }
    let flags = src[3];
    if flags & TEST != 0 {
        return fail(ReasonCode::NotAllowedValue, "/flags", "a drill (TEST): never shown as a drone".into());
    }
    if flags & LINK != 0 {
        return fail(ReasonCode::NotAllowedValue, "/flags", "a link test between two units: no alert".into());
    }
    if flags != 0 {
        return fail(ReasonCode::NotAllowedValue, "/flags", format!("flag bits {flags:#04x} are not defined"));
    }
    let tier = src[8];
    if !(1..=4).contains(&tier) {
        return fail(ReasonCode::NotAllowedValue, "/tier", format!("tier {tier}; an alert is tier 1 to 4"));
    }
    Ok(Alert {
        device_id: le(src, 4),
        seq: src[6],
        tier,
        epoch: src[9],
        score_x100: le(src, 10),
        thr1_milli: le(src, 12),
        reserved: le(src, 14),
    })
}

/// `N-%04X`, the unit's name on its own screen.
fn unit(id: u16) -> String {
    format!("N-{id:04X}")
}

impl Adapter for Volanti {
    fn id(&self) -> &'static str {
        "volanti"
    }
    fn content_type(&self) -> &'static str {
        "application/octet-stream"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/volanti.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let a = parse(src)?;
        let name = unit(a.device_id);
        let id = format!("volanti:{name}");
        let detection = Detection {
            modality: Tri::Present("acoustic".into()),
            sensor: Tri::Present(ctx.sensor_sites.sensor(id.clone())),
            bearing: Tri::Absent,
            range: Tri::Absent,
            signal: Tri::Absent,
            classes: Tri::Present(vec![Class {
                label: TIERS[usize::from(a.tier - 1)].into(),
                taxonomy: Tri::Present(TAXONOMY.into()),
                confidence: Tri::Absent,
            }]),
            classifier: Tri::Present(Classifier { name: "VolAnti".into(), version: Tri::Absent }),
        };
        let extensions = BTreeMap::from([
            ("/seq".to_owned(), Value::from(a.seq)),
            ("/epoch".to_owned(), Value::from(a.epoch)),
            ("/score_x100".to_owned(), Value::from(a.score_x100)),
            ("/thr1_milli".to_owned(), Value::from(a.thr1_milli)),
            ("/reserved".to_owned(), Value::from(a.reserved)),
        ]);
        let rec = Record {
            entity_id: id.clone(),
            kind: "observation",
            native_id: name,
            observed_at: Tri::Unknown,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Absent,
            uncertainty: Tri::Absent,
            detection: Tri::Present(detection),
            derived: vec![],
            originator: Tri::Present(id),
            extensions,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a VolAnti packet is one envelope")]);
        };
        let err = |p: &str, detail: &str| vec![reason(ReasonCode::BadFormat, p, detail)];
        let field = |p: &str, max: u64| {
            build::ext(env, p)
                .and_then(Value::as_u64)
                .filter(|v| *v <= max)
                .ok_or_else(|| err(p, "extension needed to rebuild, within its field"))
        };
        let device_id = env
            .identity
            .crosswalk
            .iter()
            .find(|c| c.system == self.id())
            .and_then(|c| c.native_id.strip_prefix("N-"))
            .filter(|h| h.len() == 4)
            .and_then(|h| u16::from_str_radix(h, 16).ok())
            .ok_or_else(|| err("/identity/crosswalk", "a volanti entry, N- and four hex digits"))?;
        let tier = match &env.detection {
            Tri::Present(Detection { classes: Tri::Present(c), .. }) => match c.as_slice() {
                [c] => TIERS.iter().position(|t| *t == c.label),
                _ => None,
            },
            _ => None,
        }
        .ok_or_else(|| err("/detection/classes", "one class, a VolAnti tier"))?;
        let mut out = vec![MAGIC[0], MAGIC[1], VERSION, 0];
        out.extend(device_id.to_le_bytes());
        out.extend([field("/seq", 0xFF)? as u8, 0, tier as u8 + 1, field("/epoch", 0xFF)? as u8]);
        for p in ["/score_x100", "/thr1_milli", "/reserved"] {
            out.extend((field(p, 0xFFFF)? as u16).to_le_bytes());
        }
        out.extend(crc16(&out).to_le_bytes());
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let a = parse(src)?;
        Ok([
            ("/magic", "534e".to_owned()),
            ("/proto_ver", VERSION.to_string()),
            ("/flags", "0".to_owned()),
            ("/device_id", unit(a.device_id)),
            ("/seq", a.seq.to_string()),
            ("/hop", "0".to_owned()),
            ("/tier", a.tier.to_string()),
            ("/epoch", a.epoch.to_string()),
            ("/score_x100", a.score_x100.to_string()),
            ("/thr1_milli", a.thr1_milli.to_string()),
            ("/reserved", a.reserved.to_string()),
            ("/crc", format!("{:04x}", le(src, 16))),
        ]
        .into_iter()
        .map(|(p, v)| (p.to_owned(), v))
        .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check value CRC catalogues give CRC-16/CCITT-FALSE: "123456789" gives 0x29B1.
    #[test]
    fn crc16_is_ccitt_false() {
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }
}
