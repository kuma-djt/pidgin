//! MeshCore, the LoRa mesh radio firmware: one node advertisement (ADVERT, payload type 4), the
//! packet a node floods to say who and where it is, as MeshCore's packet format and payload
//! documents and its firmware define them.
//!
//! One source unit is one packet as it goes over the air, the bytes MeshCore's KISS modem
//! firmware hands its host: header, transport codes when the route type carries them, path
//! length, path, payload. Any other payload type is quarantined with its type named; most are
//! encrypted for one node or one channel and carry no position anyone else can read.
//!
//! An advertisement holds the node's Ed25519 public key (its identity), the node's clock at
//! sending (a Unix time in seconds), a signature over the key, the time and the app data, and
//! the app data: flags, then the latitude and longitude in millionths of a degree, two reserved
//! features and the node's name, each there only when its flag says so. All integers are
//! little-endian.
//!
//! The signature is checked before anything is read from the app data, as the firmware checks
//! it before taking an advertisement (ed25519-dalek, strict: a small-order key or a malleable
//! signature fails too). A packet whose signature fails is quarantined: anyone can write a
//! packet with someone else's key and position, only the key's holder can sign it.

use std::collections::BTreeMap;

use ed25519_dalek::{Signature, VerifyingKey};
use pidgin_core::envelope::{Position, Space};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::bits::{hex, unhex};
use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Meshcore;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "MeshCore packet format (header, transport codes, path length, path, payload)",
        url: "https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/docs/packet_format.md",
    },
    PublicSpec {
        title: "MeshCore payloads, node advertisement and its app data",
        url: "https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/docs/payloads.md#node-advertisement",
    },
    PublicSpec {
        title: "MeshCore Mesh::onRecvPacket and Mesh::createAdvert: the signature covers the key, the time and at most 32 bytes of app data",
        url: "https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/src/Mesh.cpp#L252-L292",
    },
    PublicSpec {
        title: "MeshCore AdvertDataBuilder::encodeTo: field order; CommonCLI::buildAdvertData sends the configured location, 0, 0 when none is set",
        url: "https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/src/helpers/AdvertDataHelpers.cpp#L4-L28",
    },
];

/// Payload type 4 in header bits 2 to 5.
const ADVERT: u8 = 4;
/// Route types 0 and 3 carry two 16-bit transport codes after the header.
const TRANSPORT_FLOOD: u8 = 0;
const TRANSPORT_DIRECT: u8 = 3;
/// `MAX_PATH_SIZE`, `MAX_PACKET_PAYLOAD`, `MAX_ADVERT_DATA_SIZE`.
const MAX_PATH: usize = 64;
const MAX_PAYLOAD: usize = 184;
const MAX_APP_DATA: usize = 32;
const KEY: usize = 32;
const SIGNATURE: usize = 64;
/// App data flag bits.
const HAS_LOCATION: u8 = 0x10;
const HAS_FEATURE_1: u8 = 0x20;
const HAS_FEATURE_2: u8 = 0x40;
const HAS_NAME: u8 = 0x80;
/// 1e6 per degree.
const PER_DEG: f64 = 1e6;
const LAT_MAX: i64 = 90_000_000;
const LON_MAX: i64 = 180_000_000;

const PAYLOAD_TYPES: [&str; 16] = [
    "REQ",
    "RESPONSE",
    "TXT_MSG",
    "ACK",
    "ADVERT",
    "GRP_TXT",
    "GRP_DATA",
    "ANON_REQ",
    "PATH",
    "TRACE",
    "MULTIPART",
    "CONTROL",
    "reserved",
    "reserved",
    "reserved",
    "RAW_CUSTOM",
];

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/route_type",
        target: Target::Passthrough,
        meaning: "Header bits 0-1: 0 transport flood, 1 flood, 2 direct, 3 transport direct",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload_type",
        target: Target::Framing,
        meaning: "Header bits 2-5: 4, ADVERT",
        specials: &[special("other", Means::Rejected, "not mapped by this adapter; the payload type is named")],
    },
    FieldRule {
        pointer: "/payload_version",
        target: Target::Framing,
        meaning: "Header bits 6-7: 0, payload version 1, the only one defined",
        specials: &[special("1 to 3", Means::Rejected, "a future payload version, not defined yet")],
    },
    FieldRule {
        pointer: "/transport_codes/*",
        target: Target::Passthrough,
        meaning: "Two uint16 transport codes, only with route types 0 and 3: the first from the region scope, the second reserved",
        specials: &[special("missing", Means::Absent, "route types 1 and 2 carry none")],
    },
    FieldRule {
        pointer: "/path_length",
        target: Target::Framing,
        meaning: "Bits 0-5 the hop count, bits 6-7 the path hash size minus 1: the path is hops times size bytes, at most 64",
        specials: &[
            special("size code 3", Means::Rejected, "reserved"),
            special("path over 64 bytes", Means::Rejected, "beyond MAX_PATH_SIZE"),
        ],
    },
    FieldRule {
        pointer: "/path_hash_size",
        target: Target::Passthrough,
        meaning: "Bytes in each path hash, 1 to 3, from path_length bits 6-7",
        specials: &[],
    },
    FieldRule {
        pointer: "/path",
        target: Target::Passthrough,
        meaning: "The hashes of the repeaters the packet has passed, as lower-case hex",
        specials: &[special("empty", Means::Value, "no hops: heard straight from the node")],
    },
    FieldRule {
        pointer: "/public_key",
        target: Target::Primitive("identity.native_id"),
        meaning: "The node's Ed25519 public key, 32 bytes, as lower-case hex: the node itself. identity.entity_id is meshcore:<key>",
        specials: &[],
    },
    FieldRule {
        pointer: "/timestamp",
        target: Target::Primitive("time.observed_at"),
        meaning: "uint32, seconds since the Unix epoch on the node's own clock when it made the advertisement. The firmware's clock starts at 2024-05-15T10:52:31Z until something sets it, so a node never set reports a time after that",
        specials: &[],
    },
    FieldRule {
        pointer: "/signature",
        target: Target::Passthrough,
        meaning: "Ed25519 signature, 64 bytes as lower-case hex, by the public key over the key, the timestamp and the app data",
        specials: &[special(
            "does not verify",
            Means::Rejected,
            "not signed by the key's holder, or changed since: the firmware drops it too",
        )],
    },
    FieldRule {
        pointer: "/app_data/flags",
        target: Target::Passthrough,
        meaning: "Bits 0-3 the node type (1 chat, 2 repeater, 3 room server, 4 sensor); bit 4 location, bit 5 feature 1, bit 6 feature 2, bit 7 name present",
        specials: &[],
    },
    FieldRule {
        pointer: "/app_data/lat",
        target: Target::Primitive("space.position"),
        meaning: "int32, latitude in millionths of a degree. MeshCore names no datum; read as WGS 84, as GPS gives it",
        specials: &[
            special(
                "missing",
                Means::Unknown,
                "the location flag is clear: the node does not say where it is. space.position is unknown",
            ),
            special(
                "0 with lon 0",
                Means::Unknown,
                "the firmware sends 0, 0 when no location is set; space.position is unknown, never a point at 0, 0",
            ),
            special("beyond 90000000", Means::Rejected, "not a latitude"),
        ],
    },
    FieldRule {
        pointer: "/app_data/lon",
        target: Target::Primitive("space.position"),
        meaning: "int32, longitude in millionths of a degree",
        specials: &[special("beyond 180000000", Means::Rejected, "not a longitude")],
    },
    FieldRule {
        pointer: "/app_data/feature_1",
        target: Target::Passthrough,
        meaning: "uint16, reserved for future use",
        specials: &[special("missing", Means::Absent, "flag bit 5 is clear")],
    },
    FieldRule {
        pointer: "/app_data/feature_2",
        target: Target::Passthrough,
        meaning: "uint16, reserved for future use",
        specials: &[special("missing", Means::Absent, "flag bit 6 is clear")],
    },
    FieldRule {
        pointer: "/app_data/name",
        target: Target::Passthrough,
        meaning: "The node's name, UTF-8: the rest of the app data",
        specials: &[
            special("missing", Means::Absent, "flag bit 7 is clear"),
            special("not UTF-8", Means::Rejected, "the firmware writes only whole UTF-8 characters"),
        ],
    },
    FieldRule {
        pointer: "/app_data",
        target: Target::Framing,
        meaning: "At most 32 bytes (MAX_ADVERT_DATA_SIZE), exactly the fields its flags name",
        specials: &[
            special("over 32 bytes", Means::Rejected, "the firmware signs and reads only the first 32"),
            special("too short or bytes left over", Means::Rejected, "the flags and the bytes disagree"),
        ],
    },
];

/// One advertisement, as it was sent.
struct Advert {
    route_type: u8,
    transport_codes: Option<[u16; 2]>,
    path_hash_size: u8,
    path: Vec<u8>,
    public_key: [u8; KEY],
    timestamp: u32,
    signature: [u8; SIGNATURE],
    flags: u8,
    location: Option<(i32, i32)>,
    feature_1: Option<u16>,
    feature_2: Option<u16>,
    name: Option<String>,
}

/// Little-endian integers read off the front of a byte slice.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*head)
    }

    /// The next `N` bytes when the app data flag `on` says the field is there.
    fn flagged<const N: usize>(&mut self, on: bool, path: &str) -> Result<Option<[u8; N]>, Vec<Reason>> {
        if !on {
            return Ok(None);
        }
        self.take().map(Some).ok_or_else(|| vec![reason(ReasonCode::BadFormat, path, "its flag is set, the bytes end")])
    }
}

fn parse(src: &[u8]) -> Result<Advert, Vec<Reason>> {
    let fail = |code, path: &str, detail: String| Err(vec![reason(code, path, detail)]);
    let short = |path: &str| fail(ReasonCode::BadFormat, path, format!("the packet ends before {path}"));
    let mut r = Reader(src);
    let Some([header]) = r.take() else { return short("/route_type") };
    let (route_type, payload_type, version) = (header & 0x03, (header >> 2) & 0x0F, header >> 6);
    if payload_type != ADVERT {
        let name = PAYLOAD_TYPES[usize::from(payload_type)];
        return fail(
            ReasonCode::NotAllowedValue,
            "/payload_type",
            format!("payload type {payload_type} ({name}) is not mapped; this adapter reads ADVERT (4)"),
        );
    }
    if version != 0 {
        return fail(ReasonCode::NotAllowedValue, "/payload_version", format!("payload version code {version}"));
    }
    let transport_codes = if matches!(route_type, TRANSPORT_FLOOD | TRANSPORT_DIRECT) {
        let (Some(a), Some(b)) = (r.take(), r.take()) else { return short("/transport_codes") };
        Some([u16::from_le_bytes(a), u16::from_le_bytes(b)])
    } else {
        None
    };
    let Some([path_length]) = r.take() else { return short("/path_length") };
    if path_length >> 6 == 3 {
        return fail(ReasonCode::NotAllowedValue, "/path_length", "path hash size code 3 is reserved".into());
    }
    let path_hash_size = (path_length >> 6) + 1;
    let path_len = usize::from(path_length & 0x3F) * usize::from(path_hash_size);
    if path_len > MAX_PATH {
        return fail(ReasonCode::OutOfRange, "/path_length", format!("a {path_len}-byte path is over 64"));
    }
    let Some((path, payload)) = r.0.split_at_checked(path_len) else { return short("/path") };
    if payload.len() > MAX_PAYLOAD {
        return fail(ReasonCode::OutOfRange, "/app_data", format!("a {}-byte payload is over 184", payload.len()));
    }
    let mut r = Reader(payload);
    let Some(public_key) = r.take() else { return short("/public_key") };
    let Some(timestamp) = r.take() else { return short("/timestamp") };
    let Some(signature) = r.take() else { return short("/signature") };
    let app_data = r.0;
    if app_data.len() > MAX_APP_DATA {
        return fail(
            ReasonCode::OutOfRange,
            "/app_data",
            format!("{} bytes of app data; the firmware signs and reads only the first 32", app_data.len()),
        );
    }
    let signed = [&public_key[..], &timestamp, app_data].concat();
    let genuine = VerifyingKey::from_bytes(&public_key)
        .and_then(|k| k.verify_strict(&signed, &Signature::from_bytes(&signature)));
    if genuine.is_err() {
        return fail(
            ReasonCode::NotAllowedValue,
            "/signature",
            "the signature does not verify against the public key over the key, the timestamp and the app data".into(),
        );
    }
    let Some([flags]) = r.take() else { return short("/app_data/flags") };
    let has = |bit: u8| flags & bit != 0;
    let lat = r.flagged(has(HAS_LOCATION), "/app_data/lat")?;
    let lon = r.flagged(has(HAS_LOCATION), "/app_data/lon")?;
    let location = lat.zip(lon).map(|(lat, lon)| (i32::from_le_bytes(lat), i32::from_le_bytes(lon)));
    let feature_1 = r.flagged(has(HAS_FEATURE_1), "/app_data/feature_1")?.map(u16::from_le_bytes);
    let feature_2 = r.flagged(has(HAS_FEATURE_2), "/app_data/feature_2")?.map(u16::from_le_bytes);
    let name = if has(HAS_NAME) {
        let text = std::str::from_utf8(r.0);
        Some(text.map_err(|e| vec![reason(ReasonCode::BadFormat, "/app_data/name", e.to_string())])?.to_owned())
    } else if !r.0.is_empty() {
        return fail(
            ReasonCode::BadFormat,
            "/app_data",
            format!("{} bytes after the fields the flags name", r.0.len()),
        );
    } else {
        None
    };
    Ok(Advert {
        route_type,
        transport_codes,
        path_hash_size,
        path: path.to_vec(),
        public_key,
        timestamp: u32::from_le_bytes(timestamp),
        signature,
        flags,
        location,
        feature_1,
        feature_2,
        name,
    })
}

impl Adapter for Meshcore {
    fn id(&self) -> &'static str {
        "meshcore"
    }
    fn content_type(&self) -> &'static str {
        "application/octet-stream"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/meshcore.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let a = parse(src)?;
        let position = match a.location {
            None | Some((0, 0)) => Tri::Unknown,
            Some((lat, lon)) => {
                let mut reasons = Vec::new();
                if i64::from(lat).abs() > LAT_MAX {
                    reasons.push(reason(
                        ReasonCode::OutOfRange,
                        "/app_data/lat",
                        format!("{lat} is beyond 90 degrees"),
                    ));
                }
                if i64::from(lon).abs() > LON_MAX {
                    reasons.push(reason(
                        ReasonCode::OutOfRange,
                        "/app_data/lon",
                        format!("{lon} is beyond 180 degrees"),
                    ));
                }
                if !reasons.is_empty() {
                    return Err(reasons);
                }
                Tri::Present(Position { lat_deg: f64::from(lat) / PER_DEG, lon_deg: f64::from(lon) / PER_DEG })
            }
        };
        let mut ext = BTreeMap::from([
            ("/route_type".to_owned(), Value::from(a.route_type)),
            ("/path_hash_size".to_owned(), Value::from(a.path_hash_size)),
            ("/path".to_owned(), Value::from(hex(&a.path))),
            ("/signature".to_owned(), Value::from(hex(&a.signature))),
            ("/app_data/flags".to_owned(), Value::from(a.flags)),
        ]);
        for (i, c) in a.transport_codes.iter().flatten().enumerate() {
            ext.insert(format!("/transport_codes/{i}"), Value::from(*c));
        }
        if let (Tri::Unknown, Some((lat, lon))) = (&position, a.location) {
            // 0, 0: kept so the packet can be rebuilt; never a position.
            ext.insert("/app_data/lat".into(), Value::from(lat));
            ext.insert("/app_data/lon".into(), Value::from(lon));
        }
        for (p, v) in [("/app_data/feature_1", a.feature_1), ("/app_data/feature_2", a.feature_2)] {
            if let Some(v) = v {
                ext.insert(p.into(), Value::from(v));
            }
        }
        if let Some(name) = a.name {
            ext.insert("/app_data/name".into(), Value::from(name));
        }
        let key = hex(&a.public_key);
        let rec = Record {
            entity_id: format!("meshcore:{key}"),
            kind: "track",
            native_id: key.clone(),
            observed_at: Instant::new(a.timestamp.into(), 0).map_or(Tri::Unknown, Tri::Present),
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Present(Space {
                datum: Tri::Present("WGS84".into()),
                position,
                altitude: Tri::Absent,
                course: Tri::Absent,
                speed_mps: Tri::Absent,
            }),
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
            originator: Tri::Present(format!("meshcore:{key}")),
            extensions: ext,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a MeshCore packet is one envelope")]);
        };
        let err = |code, p: &str, detail: &str| vec![reason(code, p, detail)];
        let missing = |p: &str| err(ReasonCode::MissingRequired, p, "extension needed to rebuild");
        let int = |p: &str| build::ext(env, p).and_then(Value::as_i64).ok_or_else(|| missing(p));
        let fits = |p: &str, max: i64| {
            int(p).and_then(|v| {
                if (0..=max).contains(&v) {
                    Ok(v)
                } else {
                    Err(err(ReasonCode::OutOfRange, p, "does not fit its field"))
                }
            })
        };
        let bytes = |p: &str| build::ext(env, p).and_then(Value::as_str).and_then(unhex).ok_or_else(|| missing(p));
        let route_type = fits("/route_type", 3)? as u8;
        let path_hash_size = fits("/path_hash_size", 3)? as u8;
        let path = bytes("/path")?;
        let hops = path.len() / usize::from(path_hash_size.max(1));
        if path_hash_size == 0 || hops * usize::from(path_hash_size) != path.len() || hops > 63 || path.len() > MAX_PATH
        {
            return Err(err(ReasonCode::OutOfRange, "/path", "not a whole number of hashes within 64 bytes"));
        }
        let mut out = vec![ADVERT << 2 | route_type];
        if matches!(route_type, TRANSPORT_FLOOD | TRANSPORT_DIRECT) {
            for p in ["/transport_codes/0", "/transport_codes/1"] {
                out.extend((fits(p, 0xFFFF)? as u16).to_le_bytes());
            }
        }
        out.push((path_hash_size - 1) << 6 | hops as u8);
        out.extend(&path);
        let key = unhex(build::native_id(env, self.id()).map_err(|r| vec![r])?)
            .filter(|k| k.len() == KEY)
            .ok_or_else(|| err(ReasonCode::BadFormat, "/identity/crosswalk", "a 32-byte key in hex"))?;
        out.extend(key);
        let timestamp = match &env.time.observed_at {
            Tri::Present(t) if t.ns == 0 => u32::try_from(t.s).ok(),
            _ => None,
        }
        .ok_or_else(|| err(ReasonCode::OutOfRange, "/time/observed_at", "a whole second that fits uint32"))?;
        out.extend(timestamp.to_le_bytes());
        let signature = bytes("/signature")?;
        if signature.len() != SIGNATURE {
            return Err(err(ReasonCode::BadFormat, "/signature", "64 bytes"));
        }
        out.extend(signature);
        let flags = fits("/app_data/flags", 255)? as u8;
        out.push(flags);
        if flags & HAS_LOCATION != 0 {
            let position = match &env.space {
                Tri::Present(s) => &s.position,
                _ => &Tri::Absent,
            };
            let (lat, lon) = match position {
                Tri::Present(p) => ((p.lat_deg * PER_DEG).round() as i64, (p.lon_deg * PER_DEG).round() as i64),
                Tri::Unknown => (int("/app_data/lat")?, int("/app_data/lon")?),
                Tri::Absent => return Err(missing("/space/position")),
            };
            for (v, max, p) in [(lat, LAT_MAX, "/space/position/lat_deg"), (lon, LON_MAX, "/space/position/lon_deg")] {
                if v.abs() > max {
                    return Err(err(ReasonCode::OutOfRange, p, "does not fit its field"));
                }
                out.extend((v as i32).to_le_bytes());
            }
        }
        for (bit, p) in [(HAS_FEATURE_1, "/app_data/feature_1"), (HAS_FEATURE_2, "/app_data/feature_2")] {
            if flags & bit != 0 {
                out.extend((fits(p, 0xFFFF)? as u16).to_le_bytes());
            }
        }
        if flags & HAS_NAME != 0 {
            let name =
                build::ext(env, "/app_data/name").and_then(Value::as_str).ok_or_else(|| missing("/app_data/name"))?;
            out.extend(name.as_bytes());
        }
        // The signature is carried, not made: a packet whose fields changed since it was signed
        // is refused here, as any MeshCore node would refuse it.
        parse(&out)?;
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let a = parse(src)?;
        let mut out = vec![
            ("/route_type".to_owned(), a.route_type.to_string()),
            ("/payload_type".to_owned(), ADVERT.to_string()),
            ("/payload_version".to_owned(), "0".to_owned()),
        ];
        for (i, c) in a.transport_codes.iter().flatten().enumerate() {
            out.push((format!("/transport_codes/{i}"), c.to_string()));
        }
        let hops = a.path.len() / usize::from(a.path_hash_size);
        out.push(("/path_length".to_owned(), (((a.path_hash_size - 1) << 6) | hops as u8).to_string()));
        out.push(("/path_hash_size".to_owned(), a.path_hash_size.to_string()));
        out.push(("/path".to_owned(), hex(&a.path)));
        out.push(("/public_key".to_owned(), hex(&a.public_key)));
        out.push(("/timestamp".to_owned(), a.timestamp.to_string()));
        out.push(("/signature".to_owned(), hex(&a.signature)));
        out.push(("/app_data/flags".to_owned(), a.flags.to_string()));
        if let Some((lat, lon)) = a.location {
            out.push(("/app_data/lat".to_owned(), lat.to_string()));
            out.push(("/app_data/lon".to_owned(), lon.to_string()));
        }
        for (p, v) in [("/app_data/feature_1", a.feature_1), ("/app_data/feature_2", a.feature_2)] {
            out.extend(v.map(|v| (p.to_owned(), v.to_string())));
        }
        out.extend(a.name.map(|n| ("/app_data/name".to_owned(), n)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The over-the-air advertisement (meshcore-decoder's README) with one bit of any byte of its
    /// payload flipped: the key, the time, the signature or the app data. Every one is refused,
    /// so no position can be moved, renamed or re-dated under a node's key. The header and path
    /// are outside the signature in MeshCore too, as repeaters rewrite them.
    #[test]
    fn a_flipped_bit_anywhere_in_a_signed_advertisement_is_refused() {
        let file =
            concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures/public/meshcore/meshcore-decoder-readme-advert.bin");
        let src = std::fs::read(file).unwrap();
        assert!(parse(&src).is_ok());
        for byte in 2..src.len() {
            let mut flipped = src.clone();
            flipped[byte] ^= 1 << (byte % 8);
            assert!(parse(&flipped).is_err(), "byte {byte} flipped, accepted");
        }
    }
}
