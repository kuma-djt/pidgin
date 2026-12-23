//! ADS-B as readsb / tar1090 `aircraft.json`.
//!
//! One source unit is one whole `aircraft.json` document:
//! `{"now": <unix s>, "messages": <n>, "aircraft": [{...}, ...]}`. Each aircraft entry
//! becomes one envelope. Fields are read as the public readsb README-json.md defines them.
//! A bad aircraft entry is quarantined alone, with its own bytes, and the other entries go on;
//! only a bad document (not JSON, no aircraft array, a bad top-level field) is quarantined
//! whole.
//!
//! Number text is kept exact without changing serde_json's features: the document is first
//! validated by serde_json, then read by a small tokenizer here that keeps key order, sees
//! duplicate keys and keeps each number's source text. A number whose text a double reader
//! cannot hold exactly (more digits than a double carries, or an integer past 2^53) is
//! quarantined rather than rounded. Number spelling (`1.50` for `1.5`, exponent forms), key
//! order and whitespace are layout: the encoder writes one canonical layout and the round
//! trip names any difference under the framing pointers `""` and `/aircraft/<n>`.
//!
//! Canonical layout, written by the encoder:
//! `{"now":..,"messages":..,<other top-level keys, sorted>,"aircraft":[` LF, one entry per
//! line separated by `,` LF, LF `]}` LF. Entry keys in README order, then unknown keys
//! sorted; nested object keys sorted; no other whitespace. Numbers are the shortest decimal
//! that reads back to the same double, never with an exponent, whole values with no
//! fraction (`35000`, `12.5`). Strings as serde_json escapes them.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::{Map, Value};

use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Special, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Adsb;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "readsb, README-json.md: aircraft.json field definitions",
        url: "https://github.com/wiedehopf/readsb/blob/dev/README-json.md",
    },
    PublicSpec {
        title: "tar1090, web interface that reads aircraft.json",
        url: "https://github.com/wiedehopf/tar1090",
    },
];

/// Metres per second in one knot (1852 m per nautical mile).
const MPS_PER_KN: f64 = 1852.0 / 3600.0;
/// Metres in one international foot.
const M_PER_FT: f64 = 0.3048;
/// The largest integer a double holds exactly enough for every JSON reader: 2^53 - 1.
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
const NS_PER_S: u128 = 1_000_000_000;

/// Entry keys in README order: the order the encoder writes them in.
const ENTRY_ORDER: &[&str] = &[
    "hex",
    "type",
    "flight",
    "alt_baro",
    "alt_geom",
    "gs",
    "ias",
    "tas",
    "mach",
    "track",
    "track_rate",
    "roll",
    "mag_heading",
    "true_heading",
    "baro_rate",
    "geom_rate",
    "squawk",
    "emergency",
    "category",
    "nav_qnh",
    "nav_altitude_mcp",
    "nav_altitude_fms",
    "nav_heading",
    "nav_modes",
    "lat",
    "lon",
    "nic",
    "rc",
    "seen_pos",
    "version",
    "nic_baro",
    "nac_p",
    "nac_v",
    "sil",
    "sil_type",
    "gva",
    "sda",
    "mlat",
    "tisb",
    "messages",
    "seen",
    "rssi",
    "alert",
    "spi",
    "wd",
    "ws",
    "oat",
    "tat",
    "acas_ra",
    "gpsOkBefore",
    "r",
    "t",
    "desc",
    "dbFlags",
    "lastPosition",
    "rr_lat",
    "rr_lon",
];

const OMITTED: Special = special(
    "missing",
    Means::Absent,
    "README: keys are omitted when data is not available. The extension is omitted and the encoder omits the key",
);
const NULL_CARRIED: Special =
    special("null", Means::Value, "README never writes null; carried as null in extensions so nothing is lost");
/// The usual specials of a passthrough field.
const PASS: &[Special] = &[OMITTED, NULL_CARRIED];

const fn pass(pointer: &'static str, meaning: &'static str) -> FieldRule {
    FieldRule { pointer, target: Target::Passthrough, meaning, specials: PASS }
}

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "",
        target: Target::Framing,
        meaning: "Document layout: top-level key order, insignificant whitespace, and the spelling of top-level numbers and strings. The encoder writes one canonical layout",
        specials: &[
            special("not JSON", Means::Rejected, "Not valid JSON, or not an object: the document is quarantined"),
            special(
                "inexact number",
                Means::Rejected,
                "Any number in the document whose text a double reader cannot hold exactly (more digits than a double carries, an integer past 2^53) quarantines the aircraft it is in, or the document when it is outside every aircraft; it is never rounded",
            ),
            special(
                "duplicate key",
                Means::Rejected,
                "A key listed twice quarantines the aircraft it is in, or the document when it is outside every aircraft",
            ),
        ],
    },
    FieldRule {
        pointer: "/now",
        target: Target::Primitive("time.observed_at"),
        meaning: "Time the file was generated, seconds since the Unix epoch (UTC), decimal. Carried in every envelope's extensions; time.observed_at is now - seen_pos. received_at comes from the ingest context, never from now",
        specials: &[
            special("missing", Means::Unknown, "observed_at is unknown; nothing is inferred from received_at"),
            special("null", Means::Unknown, "observed_at is unknown; now is carried as null"),
            special("negative or not a number", Means::Rejected, "The document is quarantined"),
        ],
    },
    pass("/messages", "Total Mode S messages processed since readsb started"),
    FieldRule {
        pointer: "/aircraft",
        target: Target::Framing,
        meaning: "Array of aircraft entries; one envelope per entry, in order",
        specials: &[
            special("missing", Means::Rejected, "No aircraft array: the document is quarantined"),
            special(
                "[]",
                Means::Rejected,
                "No aircraft: nothing to translate, the document is quarantined with a reason",
            ),
            special("not an array", Means::Rejected, "The document is quarantined"),
        ],
    },
    FieldRule {
        pointer: "/aircraft/*",
        target: Target::Framing,
        meaning: "One aircraft entry: its key order (nested keys included) and the spelling of its numbers and strings. The encoder writes keys in README order, then unknown keys sorted",
        specials: &[special("not an object", Means::Rejected, "This entry is quarantined alone; the others go on")],
    },
    FieldRule {
        pointer: "/aircraft/*/hex",
        target: Target::Primitive("identity.native_id"),
        meaning: "24-bit ICAO address, 6 hex digits, kept as written. Entity ID and originator are adsb:<hex>",
        specials: &[
            special(
                "~xxxxxx",
                Means::Value,
                "README: a leading ~ marks a non-ICAO address (for example TIS-B). Kept as part of the ID, so it never collides with the ICAO address of the same digits",
            ),
            special("missing", Means::Rejected, "An entry without an address cannot be identified"),
            special("null", Means::Rejected, "An entry without an address cannot be identified"),
            special("other", Means::Rejected, "Anything but an optional ~ and 6 hex digits"),
        ],
    },
    pass(
        "/aircraft/*/type",
        "Type of underlying messages or best source (adsb_icao, adsb_icao_nt, adsr_icao, tisb_icao, adsc, mlat, other, mode_s, adsb_other, adsr_other, tisb_other, tisb_trackfile)",
    ),
    FieldRule {
        pointer: "/aircraft/*/flight",
        target: Target::Passthrough,
        meaning: "Callsign or registration, 8 characters, carried with its space padding",
        specials: &[
            OMITTED,
            NULL_CARRIED,
            special("        ", Means::Unknown, "All spaces: no callsign. Carried as sent"),
            special("empty", Means::Unknown, "No callsign. Carried as sent"),
        ],
    },
    FieldRule {
        pointer: "/aircraft/*/alt_baro",
        target: Target::Passthrough,
        meaning: "Barometric altitude, feet, as a number (pressure altitude, not a datum height; no envelope primitive)",
        specials: &[
            OMITTED,
            NULL_CARRIED,
            special(
                "ground",
                Means::Value,
                "README: the string \"ground\" means the aircraft is on the ground. Carried as the string",
            ),
        ],
    },
    FieldRule {
        pointer: "/aircraft/*/alt_geom",
        target: Target::Primitive("space.altitude"),
        meaning: "Geometric (GNSS/INS) altitude, feet, referenced to the WGS84 ellipsoid (README): HAE, converted to metres",
        specials: &[
            special("missing", Means::Absent, "README: omitted when not available. Altitude is absent"),
            special(
                "null",
                Means::Unknown,
                "README never writes null; altitude is unknown and the encoder writes null",
            ),
            special("not a number", Means::Rejected, "This aircraft is quarantined alone; the others go on"),
            special(
                "unrecoverable",
                Means::Rejected,
                "A value whose text cannot be recovered exactly after the ft to m conversion quarantines this aircraft alone",
            ),
        ],
    },
    FieldRule {
        pointer: "/aircraft/*/gs",
        target: Target::Primitive("space.speed"),
        meaning: "Ground speed, knots, converted to m/s",
        specials: &[
            special("missing", Means::Absent, "README: omitted when not available. Speed is absent"),
            special("null", Means::Unknown, "README never writes null; speed is unknown and the encoder writes null"),
            special(
                "negative or not a number",
                Means::Rejected,
                "This aircraft is quarantined alone; the others go on",
            ),
            special(
                "unrecoverable",
                Means::Rejected,
                "A value whose text cannot be recovered exactly after the kn to m/s conversion quarantines this aircraft alone",
            ),
        ],
    },
    pass("/aircraft/*/ias", "Indicated air speed, knots"),
    pass("/aircraft/*/tas", "True air speed, knots"),
    pass("/aircraft/*/mach", "Mach number"),
    FieldRule {
        pointer: "/aircraft/*/track",
        target: Target::Primitive("space.course"),
        meaning: "True track over ground, degrees: course, reference true",
        specials: &[
            special("missing", Means::Absent, "README: omitted when not available. Course is absent"),
            special("null", Means::Unknown, "README never writes null; course is unknown and the encoder writes null"),
            special(
                "outside [0, 360) or not a number",
                Means::Rejected,
                "This aircraft is quarantined alone; the others go on",
            ),
        ],
    },
    pass("/aircraft/*/track_rate", "Rate of change of track, degrees per second"),
    pass("/aircraft/*/roll", "Roll, degrees, negative is left roll"),
    pass(
        "/aircraft/*/mag_heading",
        "Heading, degrees clockwise from magnetic north (heading is not course; no envelope primitive)",
    ),
    pass(
        "/aircraft/*/true_heading",
        "Heading, degrees clockwise from true north; README: usually sent only on the ground, in the air often derived from magnetic heading (no envelope primitive)",
    ),
    pass("/aircraft/*/baro_rate", "Rate of change of barometric altitude, feet per minute"),
    pass("/aircraft/*/geom_rate", "Rate of change of geometric altitude, feet per minute"),
    pass("/aircraft/*/squawk", "Mode A code, 4 octal digits, as a string"),
    pass(
        "/aircraft/*/emergency",
        "ADS-B emergency or priority status: none, general, lifeguard, minfuel, nordo, unlawful, downed, reserved",
    ),
    pass("/aircraft/*/category", "Emitter category, A0 to D7"),
    pass("/aircraft/*/nav_qnh", "Altimeter setting (QFE or QNH/QNE), hPa"),
    pass("/aircraft/*/nav_altitude_mcp", "Selected altitude from the MCP/FCU or equivalent"),
    pass("/aircraft/*/nav_altitude_fms", "Selected altitude from the FMS"),
    pass("/aircraft/*/nav_heading", "Selected heading; README: true or magnetic is not defined, mostly magnetic"),
    pass("/aircraft/*/nav_modes", "Engaged automation modes, an array of strings"),
    FieldRule {
        pointer: "/aircraft/*/lat",
        target: Target::Primitive("space.position"),
        meaning: "Latitude, decimal degrees. README names no datum for lat/lon; the declaration says WGS84 and a reviewer must confirm it",
        specials: &[
            special("missing", Means::Absent, "Both lat and lon omitted: position is absent"),
            special(
                "one side",
                Means::Unknown,
                "Only one of lat and lon present, or either null: position is unknown and the raw values that were sent ride in extensions",
            ),
            special("null", Means::Unknown, "See one side"),
            special(
                "beyond +-90 or not a number",
                Means::Rejected,
                "This aircraft is quarantined alone; the others go on",
            ),
        ],
    },
    FieldRule {
        pointer: "/aircraft/*/lon",
        target: Target::Primitive("space.position"),
        meaning: "Longitude, decimal degrees (see lat on the datum)",
        specials: &[
            special("missing", Means::Absent, "Both lat and lon omitted: position is absent"),
            special("one side", Means::Unknown, "See lat"),
            special("null", Means::Unknown, "See lat"),
            special(
                "beyond +-180 or not a number",
                Means::Rejected,
                "This aircraft is quarantined alone; the others go on",
            ),
        ],
    },
    pass("/aircraft/*/nic", "Navigation Integrity Category, a category not a distance; not mapped to uncertainty"),
    pass(
        "/aircraft/*/rc",
        "Radius of containment, metres: an integrity bound derived from NIC, not a CEP; not mapped to uncertainty",
    ),
    FieldRule {
        pointer: "/aircraft/*/seen_pos",
        target: Target::Primitive("time.observed_at"),
        meaning: "Seconds before now that the position was last updated (README). time.observed_at = now - seen_pos, exact decimal subtraction to the nanosecond, no floating point arithmetic",
        specials: &[
            special("missing", Means::Unknown, "observed_at is unknown: never defaulted to now or to received_at"),
            special("null", Means::Unknown, "observed_at is unknown; seen_pos rides in extensions as null"),
            special(
                "not exact",
                Means::Unknown,
                "now - seen_pos finer than 1 ns, before the epoch or past the instant range, or now missing: observed_at is unknown and seen_pos rides in extensions",
            ),
            special(
                "negative or not a number",
                Means::Rejected,
                "This aircraft is quarantined alone; the others go on",
            ),
        ],
    },
    pass("/aircraft/*/version", "ADS-B version number: 0, 1, 2 (3-7 reserved)"),
    pass("/aircraft/*/nic_baro", "Navigation Integrity Category for barometric altitude"),
    pass(
        "/aircraft/*/nac_p",
        "Navigation Accuracy Category for position: a category, not a CEP value; not mapped to uncertainty",
    ),
    pass("/aircraft/*/nac_v", "Navigation Accuracy Category for velocity"),
    pass("/aircraft/*/sil", "Source Integrity Level; not a confidence in [0, 1], not mapped to uncertainty"),
    pass("/aircraft/*/sil_type", "Interpretation of SIL: unknown, perhour, persample"),
    pass("/aircraft/*/gva", "Geometric Vertical Accuracy"),
    pass("/aircraft/*/sda", "System Design Assurance"),
    pass("/aircraft/*/mlat", "List of fields derived from MLAT data"),
    pass("/aircraft/*/tisb", "List of fields derived from TIS-B data"),
    pass("/aircraft/*/messages", "Total Mode S messages received from this aircraft"),
    pass("/aircraft/*/seen", "Seconds before now that any message was last received from this aircraft"),
    pass("/aircraft/*/rssi", "Recent average signal power, dBFS, always negative"),
    pass("/aircraft/*/alert", "Flight status alert bit"),
    pass("/aircraft/*/spi", "Flight status special position identification bit"),
    pass("/aircraft/*/wd", "Wind direction, calculated by readsb"),
    pass("/aircraft/*/ws", "Wind speed, calculated by readsb"),
    pass("/aircraft/*/oat", "Outside air temperature, degrees C, calculated by readsb"),
    pass("/aircraft/*/tat", "Total air temperature, degrees C, calculated by readsb"),
    pass("/aircraft/*/acas_ra", "Experimental ACAS resolution advisory data, format may change; carried as-is"),
    pass("/aircraft/*/gpsOkBefore", "Experimental: time before GPS was lost or degraded"),
    pass("/aircraft/*/r", "Registration from the receiver's database"),
    pass("/aircraft/*/t", "Aircraft type from the receiver's database"),
    pass("/aircraft/*/desc", "Long type name from the receiver's database"),
    pass("/aircraft/*/dbFlags", "Database flags bitfield: military 1, interesting 2, PIA 4, LADD 8"),
    pass(
        "/aircraft/*/lastPosition",
        "Last valid position (lat, lon, nic, rc, seen_pos) when the regular position is older than 60 s; an object carried as-is, not mapped to space",
    ),
    pass("/aircraft/*/rr_lat", "Rough estimated latitude from the receiver's location; not mapped to space"),
    pass("/aircraft/*/rr_lon", "Rough estimated longitude from the receiver's location; not mapped to space"),
    pass(
        "/aircraft/*/*",
        "Any other entry key: not in the README list, carried as-is (value and type) so a newer readsb field is never lost",
    ),
    pass("/*", "Any other top-level key: carried as-is in every envelope of the document"),
];

/// A JSON value as read from the source, key order kept.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Node>),
    Obj(Vec<(String, Node)>),
}

/// JSON pointer token for an object key.
fn esc(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn unesc(token: &str) -> String {
    token.replace("~1", "/").replace("~0", "~")
}

/// The canonical text of a number: the shortest decimal that reads back to the same double,
/// no exponent, no fraction on whole values. Zero has no sign.
fn num_text(v: f64) -> String {
    if v == 0.0 { "0".to_owned() } else { format!("{v}") }
}

fn str_text(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The exact decimal value of a JSON number text: (negative, significant digits, power of
/// ten). Zero is `(false, "", 0)`. `None` when the text is not a JSON number.
fn norm(text: &str) -> Option<(bool, String, i64)> {
    let (neg, rest) = match text.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, text),
    };
    let (mant, exp) = match rest.find(['e', 'E']) {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let exp: i64 = match exp {
        None => 0,
        Some(e) => {
            let (sign, digits) = match e.as_bytes().first() {
                Some(b'-') => (-1, &e[1..]),
                Some(b'+') => (1, &e[1..]),
                _ => (1, e),
            };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            // Saturate far beyond any double's range; the value is checked against a double later.
            let n = digits.bytes().fold(0i64, |a, b| (a * 10 + i64::from(b - b'0')).min(1 << 40));
            sign * n
        }
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    if int.is_empty() || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let all = format!("{int}{frac}");
    let mut e = exp - frac.len() as i64;
    let digits = all.trim_start_matches('0');
    let trimmed = digits.trim_end_matches('0');
    if trimmed.is_empty() {
        return Some((false, String::new(), 0));
    }
    e += (digits.len() - trimmed.len()) as i64;
    Some((neg, trimmed.to_owned(), e))
}

/// A non-negative decimal text as whole nanoseconds, if it is exactly that.
fn decimal_ns(text: &str) -> Option<u128> {
    let (neg, digits, e) = norm(text)?;
    if digits.is_empty() {
        return Some(0);
    }
    if neg || digits.len() > 38 {
        return None;
    }
    let e9 = u32::try_from(e.checked_add(9)?).ok()?;
    let d: u128 = digits.parse().ok()?;
    d.checked_mul(10u128.checked_pow(e9)?)
}

/// Whole nanoseconds as the shortest decimal seconds text.
fn ns_text(ns: u128) -> String {
    let (s, f) = (ns / NS_PER_S, ns % NS_PER_S);
    if f == 0 { s.to_string() } else { format!("{s}.{}", format!("{f:09}").trim_end_matches('0')) }
}

/// The source value `v` with `v * per == target`, written with the fewest digits. Undoes a
/// unit conversion without inventing precision.
fn inverse(target: f64, per: f64) -> Option<f64> {
    if target == 0.0 {
        return Some(0.0);
    }
    let c = target / per;
    if !c.is_finite() {
        return None;
    }
    // Neighbours by magnitude; the sign bit is put back after.
    let bits = i64::try_from(c.abs().to_bits()).ok()?;
    for n in 1..=17usize {
        for d in -4i64..=4 {
            let Some(b) = bits.checked_add(d).and_then(|b| u64::try_from(b).ok()) else { continue };
            let cand = f64::from_bits(b).copysign(c);
            let Ok(v) = format!("{:.*e}", n - 1, cand).parse::<f64>() else { continue };
            if v * per == target {
                return Some(v);
            }
        }
    }
    None
}

/// A JSON value for the envelope: whole numbers up to 2^53 - 1 as integers.
fn to_value(n: &Node) -> Value {
    match n {
        Node::Null => Value::Null,
        Node::Bool(b) => Value::Bool(*b),
        Node::Num(v) if v.fract() == 0.0 && v.abs() <= MAX_SAFE => Value::from(*v as i64),
        Node::Num(v) => serde_json::Number::from_f64(*v).map_or(Value::Null, Value::Number),
        Node::Str(s) => Value::String(s.clone()),
        Node::Arr(a) => Value::Array(a.iter().map(to_value).collect()),
        Node::Obj(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), to_value(v))).collect::<Map<_, _>>()),
    }
}

/// Canonical text of a value: what the encoder writes.
fn write_value(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => out.push_str(&i.to_string()),
            (None, Some(f)) => out.push_str(&num_text(f)),
            (None, None) => out.push_str(&n.to_string()),
        },
        Value::String(s) => out.push_str(&str_text(s)),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(x, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&str_text(k));
                out.push(':');
                write_value(x, out);
            }
            out.push('}');
        }
    }
}

fn value_text(v: &Value) -> String {
    let mut s = String::new();
    write_value(v, &mut s);
    s
}

/// Key order of a value, nested objects included: `{a,b{c,d}}`. Empty for scalars.
fn keys_desc(n: &Node) -> String {
    match n {
        Node::Obj(m) => {
            let inner: Vec<String> = m.iter().map(|(k, v)| format!("{}{}", esc(k), keys_desc(v))).collect();
            format!("{{{}}}", inner.join(","))
        }
        Node::Arr(a) if a.iter().any(|x| matches!(x, Node::Obj(_) | Node::Arr(_))) => {
            format!("[{}]", a.iter().map(keys_desc).collect::<Vec<_>>().join(","))
        }
        _ => String::new(),
    }
}

/// Tokenizer over a document serde_json has already accepted. Never panics: every index
/// is checked, and any surprise is `None`.
struct Reader<'a> {
    b: &'a [u8],
    i: usize,
    /// Insignificant whitespace runs, in order.
    ws: Vec<String>,
    /// Tokens whose text is not the canonical text: (pointer, how it was written).
    spelled: Vec<(String, String)>,
    /// Byte spans of the elements of `/aircraft`.
    spans: Vec<(usize, usize)>,
    errs: Vec<Reason>,
}

impl Reader<'_> {
    fn skip_ws(&mut self) {
        let start = self.i;
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
        if self.i > start {
            self.ws.push(String::from_utf8_lossy(&self.b[start..self.i]).into_owned());
        }
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        (self.b.get(self.i) == Some(&c)).then(|| self.i += 1)
    }

    /// A string token: its value and its source text.
    fn string(&mut self) -> Option<(String, String)> {
        let start = self.i;
        self.eat(b'"')?;
        loop {
            match self.b.get(self.i)? {
                b'\\' => self.i += 2,
                b'"' => break,
                _ => self.i += 1,
            }
        }
        self.i += 1;
        let raw = std::str::from_utf8(self.b.get(start..self.i)?).ok()?;
        let s: String = serde_json::from_str(raw).ok()?;
        Some((s, raw.to_owned()))
    }

    fn value(&mut self, ptr: &str, depth: usize) -> Option<Node> {
        if depth > 200 {
            return None;
        }
        self.skip_ws();
        match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut members: Vec<(String, Node)> = Vec::new();
                self.skip_ws();
                if self.eat(b'}').is_some() {
                    return Some(Node::Obj(members));
                }
                loop {
                    self.skip_ws();
                    let (key, raw) = self.string()?;
                    let child = format!("{ptr}/{}", esc(&key));
                    if raw != str_text(&key) {
                        self.spelled.push((child.clone(), format!("key {raw}")));
                    }
                    if members.iter().any(|(k, _)| *k == key) {
                        self.errs.push(reason(ReasonCode::Duplicate, &child, "key listed twice in one object"));
                    }
                    self.skip_ws();
                    self.eat(b':')?;
                    let v = self.value(&child, depth + 1)?;
                    members.push((key, v));
                    self.skip_ws();
                    match *self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Node::Obj(members));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.skip_ws();
                if self.eat(b']').is_some() {
                    return Some(Node::Arr(items));
                }
                loop {
                    self.skip_ws();
                    let start = self.i;
                    let v = self.value(&format!("{ptr}/{}", items.len()), depth + 1)?;
                    if ptr == "/aircraft" && depth == 1 {
                        self.spans.push((start, self.i));
                    }
                    items.push(v);
                    self.skip_ws();
                    match *self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Node::Arr(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => {
                let (s, raw) = self.string()?;
                if raw != str_text(&s) {
                    self.spelled.push((ptr.to_owned(), raw));
                }
                Some(Node::Str(s))
            }
            b't' => self.literal(b"true", Node::Bool(true)),
            b'f' => self.literal(b"false", Node::Bool(false)),
            b'n' => self.literal(b"null", Node::Null),
            _ => {
                let start = self.i;
                while matches!(self.b.get(self.i), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
                    self.i += 1;
                }
                let raw = std::str::from_utf8(self.b.get(start..self.i)?).ok()?;
                let v: f64 = raw.parse().ok()?;
                let canon = num_text(v);
                if !v.is_finite() || norm(raw)? != norm(&canon)? {
                    self.errs.push(reason(
                        ReasonCode::OutOfRange,
                        ptr,
                        format!("{raw} has more precision than a double holds; a reader would round it to {canon}"),
                    ));
                } else if raw != canon {
                    self.spelled.push((ptr.to_owned(), raw.to_owned()));
                }
                Some(Node::Num(v))
            }
        }
    }

    fn literal(&mut self, word: &[u8], n: Node) -> Option<Node> {
        let end = self.i.checked_add(word.len())?;
        (self.b.get(self.i..end)? == word).then(|| {
            self.i = end;
            n
        })
    }
}

/// Members of an object, in source order.
type Members = Vec<(String, Node)>;

/// A parsed document.
struct Doc {
    /// Top-level members in source order; `aircraft` included.
    top: Vec<(String, Node)>,
    /// Aircraft entries: members and the entry's byte span. An entry that is not an object
    /// has no members here and a reason in `entry_errs`.
    entries: Vec<(Members, (usize, usize))>,
    /// Reasons that belong to one aircraft entry, by entry index. That entry is quarantined
    /// alone; the others go on.
    entry_errs: Vec<Vec<Reason>>,
    ws: Vec<String>,
    spelled: Vec<(String, String)>,
}

fn parse(src: &[u8]) -> Result<Doc, Vec<Reason>> {
    if let Err(e) = serde_json::from_slice::<serde::de::IgnoredAny>(src) {
        return Err(vec![reason(ReasonCode::NotJson, "", e.to_string())]);
    }
    let mut r = Reader { b: src, i: 0, ws: vec![], spelled: vec![], spans: vec![], errs: vec![] };
    let root = r.value("", 0);
    r.skip_ws();
    let Some(root) = root.filter(|_| r.i == src.len()) else {
        return Err(vec![reason(ReasonCode::NotJson, "", "could not read the document")]);
    };
    // A reason inside one aircraft entry belongs to that entry; any other quarantines the
    // document.
    let (in_entry, doc_errs): (Vec<_>, Vec<_>) =
        std::mem::take(&mut r.errs).into_iter().partition(|e| entry_index(&e.path).is_some_and(|i| i < r.spans.len()));
    if !doc_errs.is_empty() {
        return Err(doc_errs.into_iter().chain(in_entry).collect());
    }
    let Node::Obj(top) = root else {
        return Err(vec![reason(ReasonCode::NotObject, "", "aircraft.json is an object")]);
    };
    let items = match top.iter().find(|(k, _)| k == "aircraft") {
        None => return Err(vec![reason(ReasonCode::MissingRequired, "/aircraft", "no aircraft array")]),
        Some((_, Node::Arr(a))) => a,
        Some(_) => return Err(vec![reason(ReasonCode::WrongType, "/aircraft", "aircraft is an array")]),
    };
    if items.is_empty() {
        return Err(vec![reason(
            ReasonCode::EmptyValue,
            "/aircraft",
            "no aircraft in the document: nothing to translate",
        )]);
    }
    if r.spans.len() != items.len() {
        return Err(vec![reason(ReasonCode::BadFormat, "/aircraft", "entry spans do not match the entries")]);
    }
    let mut entries = Vec::with_capacity(items.len());
    let mut entry_errs = vec![Vec::new(); items.len()];
    for (i, (item, span)) in items.iter().zip(&r.spans).enumerate() {
        match item {
            Node::Obj(m) => entries.push((m.clone(), *span)),
            _ => {
                entries.push((Vec::new(), *span));
                entry_errs[i].push(reason(
                    ReasonCode::NotObject,
                    &format!("/aircraft/{i}"),
                    "an aircraft entry is an object",
                ));
            }
        }
    }
    for e in in_entry {
        if let Some(i) = entry_index(&e.path) {
            entry_errs[i].push(e);
        }
    }
    Ok(Doc { top, entries, entry_errs, ws: r.ws, spelled: r.spelled })
}

/// The aircraft entry a pointer is in: `Some(3)` for `/aircraft/3` and `/aircraft/3/lat`.
fn entry_index(path: &str) -> Option<usize> {
    let rest = path.strip_prefix("/aircraft/")?;
    let digits = rest.split('/').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    digits.parse().ok()
}

fn get<'a>(m: &'a [(String, Node)], key: &str) -> Option<&'a Node> {
    m.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn hex_ok(h: &str) -> bool {
    let digits = h.strip_prefix('~').unwrap_or(h);
    digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A number field that may be null: `Ok(None)` for null.
fn num_or_null(n: &Node, p: &str, errs: &mut Vec<Reason>) -> Option<Option<f64>> {
    match n {
        Node::Null => Some(None),
        Node::Num(v) => Some(Some(*v)),
        _ => {
            errs.push(reason(ReasonCode::WrongType, p, "expected a number"));
            None
        }
    }
}

/// `v` converted with `per`, if the source value comes back exactly.
fn convert(v: f64, per: f64, p: &str, errs: &mut Vec<Reason>) -> Option<f64> {
    let out = v * per;
    if out.is_finite() && inverse(out, per).map(f64::to_bits) == Some(v.to_bits()) {
        Some(out)
    } else {
        errs.push(reason(
            ReasonCode::OutOfRange,
            p,
            format!("{} cannot be recovered exactly after unit conversion", num_text(v)),
        ));
        None
    }
}

impl Adapter for Adsb {
    fn id(&self) -> &'static str {
        "adsb"
    }
    fn content_type(&self) -> &'static str {
        "application/json"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/adsb.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let doc = parse(src)?;
        let mut errs = Vec::new();
        let mut doc_ext = BTreeMap::new();
        for (k, v) in &doc.top {
            if k != "aircraft" {
                doc_ext.insert(format!("/{}", esc(k)), to_value(v));
            }
        }
        let now_ns = match get(&doc.top, "now") {
            None | Some(Node::Null) => None,
            Some(Node::Num(v)) if *v >= 0.0 => decimal_ns(&num_text(*v)),
            Some(Node::Num(_)) => {
                errs.push(reason(ReasonCode::OutOfRange, "/now", "now is negative"));
                None
            }
            Some(_) => {
                errs.push(reason(ReasonCode::WrongType, "/now", "now is a number of seconds"));
                None
            }
        };

        // A bad document-level field quarantines the whole document; a bad aircraft only itself.
        let doc_errs = errs;
        let mut out = Vec::with_capacity(doc.entries.len());
        for (i, (members, (start, end))) in doc.entries.iter().enumerate() {
            let raw = src.get(*start..*end).unwrap_or(src);
            let quarantine = |reasons: Vec<Reason>| Decoded::Quarantined { raw: raw.to_vec(), reasons };
            let mut errs = doc.entry_errs[i].clone();
            if errs.iter().any(|e| e.code == ReasonCode::NotObject) {
                out.push(quarantine(errs));
                continue;
            }
            let base = format!("/aircraft/{i}");
            let p = |k: &str| format!("{base}/{}", esc(k));
            let mut ext = doc_ext.clone();
            let hex = match get(members, "hex") {
                Some(Node::Str(h)) if hex_ok(h) => h.clone(),
                Some(Node::Str(h)) => {
                    errs.push(reason(
                        ReasonCode::BadFormat,
                        &p("hex"),
                        format!("{h:?} is not an optional ~ and 6 hex digits"),
                    ));
                    out.push(quarantine(errs));
                    continue;
                }
                Some(_) => {
                    errs.push(reason(ReasonCode::WrongType, &p("hex"), "hex is a string"));
                    out.push(quarantine(errs));
                    continue;
                }
                None => {
                    errs.push(reason(ReasonCode::MissingRequired, &p("hex"), "an entry needs its address"));
                    out.push(quarantine(errs));
                    continue;
                }
            };
            for (k, v) in members {
                if !matches!(k.as_str(), "hex" | "lat" | "lon" | "alt_geom" | "gs" | "track" | "seen_pos") {
                    ext.insert(p(k), to_value(v));
                }
            }

            // Position: both sides or nothing is clean; anything else is unknown with the raw values kept.
            let (lat, lon) = (get(members, "lat"), get(members, "lon"));
            let lat_v = lat.and_then(|n| num_or_null(n, &p("lat"), &mut errs));
            let lon_v = lon.and_then(|n| num_or_null(n, &p("lon"), &mut errs));
            let position = match (lat_v, lon_v) {
                (Some(Some(la)), Some(Some(lo))) => {
                    if !(-90.0..=90.0).contains(&la) {
                        errs.push(reason(
                            ReasonCode::OutOfRange,
                            &p("lat"),
                            format!("{} is beyond 90 degrees", num_text(la)),
                        ));
                    }
                    if !(-180.0..=180.0).contains(&lo) {
                        errs.push(reason(
                            ReasonCode::OutOfRange,
                            &p("lon"),
                            format!("{} is beyond 180 degrees", num_text(lo)),
                        ));
                    }
                    Tri::Present(Position { lat_deg: la, lon_deg: lo })
                }
                _ if lat.is_none() && lon.is_none() => Tri::Absent,
                _ => {
                    for (k, n) in [("lat", lat), ("lon", lon)] {
                        if let Some(n) = n {
                            ext.insert(p(k), to_value(n));
                        }
                    }
                    Tri::Unknown
                }
            };
            let altitude = match get(members, "alt_geom").map(|n| num_or_null(n, &p("alt_geom"), &mut errs)) {
                None | Some(None) => Tri::Absent,
                Some(Some(None)) => Tri::Unknown,
                Some(Some(Some(ft))) => match convert(ft, M_PER_FT, &p("alt_geom"), &mut errs) {
                    Some(m) => Tri::Present(Altitude { value_m: m, reference: Tri::Present("HAE".into()) }),
                    None => Tri::Absent,
                },
            };
            let speed = match get(members, "gs").map(|n| num_or_null(n, &p("gs"), &mut errs)) {
                None | Some(None) => Tri::Absent,
                Some(Some(None)) => Tri::Unknown,
                Some(Some(Some(kn))) if kn < 0.0 => {
                    errs.push(reason(ReasonCode::OutOfRange, &p("gs"), "ground speed is negative"));
                    Tri::Absent
                }
                Some(Some(Some(kn))) => convert(kn, MPS_PER_KN, &p("gs"), &mut errs).map_or(Tri::Absent, Tri::Present),
            };
            let course = match get(members, "track").map(|n| num_or_null(n, &p("track"), &mut errs)) {
                None | Some(None) => Tri::Absent,
                Some(Some(None)) => Tri::Unknown,
                Some(Some(Some(t))) if (0.0..360.0).contains(&t) => {
                    Tri::Present(Course { value_deg: t, reference: Tri::Present("true".into()) })
                }
                Some(Some(Some(t))) => {
                    errs.push(reason(
                        ReasonCode::OutOfRange,
                        &p("track"),
                        format!("{} is outside [0, 360)", num_text(t)),
                    ));
                    Tri::Absent
                }
            };
            let any_space = ["lat", "lon", "alt_geom", "gs", "track"].iter().any(|k| get(members, k).is_some());
            let space = if any_space {
                Tri::Present(Space {
                    datum: Tri::Present("WGS84".into()),
                    position,
                    altitude,
                    course,
                    speed_mps: speed,
                })
            } else {
                Tri::Absent
            };

            let observed_at = match get(members, "seen_pos") {
                None => Tri::Unknown,
                Some(n) => {
                    let exact = match n {
                        Node::Num(s) if *s < 0.0 => {
                            errs.push(reason(ReasonCode::OutOfRange, &p("seen_pos"), "seen_pos is negative"));
                            None
                        }
                        Node::Num(s) => decimal_ns(&num_text(*s))
                            .zip(now_ns)
                            .and_then(|(seen, now)| now.checked_sub(seen))
                            .and_then(Instant::from_total_ns),
                        Node::Null => None,
                        _ => {
                            errs.push(reason(ReasonCode::WrongType, &p("seen_pos"), "seen_pos is a number of seconds"));
                            None
                        }
                    };
                    match exact {
                        Some(t) => Tri::Present(t),
                        None => {
                            ext.insert(p("seen_pos"), to_value(n));
                            Tri::Unknown
                        }
                    }
                }
            };

            let rec = Record {
                entity_id: format!("adsb:{hex}"),
                kind: "track",
                native_id: hex.clone(),
                observed_at,
                source_clock: Tri::Absent,
                valid_until: Tri::Absent,
                space,
                uncertainty: Tri::Absent,
                detection: Tri::Absent,
                derived: vec![],
                originator: Tri::Present(format!("adsb:{hex}")),
                extensions: ext,
            };
            out.push(if errs.is_empty() {
                Decoded::Envelope(build::envelope(self, ctx, raw, i, rec))
            } else {
                quarantine(errs)
            });
        }
        if doc_errs.is_empty() {
            Ok(out)
        } else {
            let entry_errs = out.into_iter().filter_map(|d| match d {
                Decoded::Quarantined { reasons, .. } => Some(reasons),
                Decoded::Envelope(_) => None,
            });
            Err(doc_errs.into_iter().chain(entry_errs.flatten()).collect())
        }
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let fail = |p: &str, d: &str| vec![reason(ReasonCode::BadFormat, p, d)];
        let Some(first) = envelopes.first() else {
            return Err(fail("", "a document needs at least one envelope"));
        };
        let doc_level = |env: &Envelope| -> BTreeMap<String, Value> {
            env.payload
                .extensions
                .iter()
                .filter(|(k, _)| k.len() > 1 && !k[1..].contains('/'))
                .map(|(k, v)| (unesc(&k[1..]), v.clone()))
                .collect()
        };
        let top = doc_level(first);
        if envelopes.iter().any(|e| doc_level(e) != top) {
            return Err(fail("", "envelopes of one document disagree on its top-level fields"));
        }
        if top.contains_key("aircraft") {
            return Err(fail("/aircraft", "aircraft is rebuilt from the envelopes, not carried"));
        }
        let now_ns = match top.get("now") {
            Some(Value::Number(n)) => n.as_f64().and_then(|f| decimal_ns(&num_text(f))),
            _ => None,
        };

        let mut out = String::from("{");
        let mut keys: Vec<&str> = ["now", "messages"].into_iter().filter(|k| top.contains_key(*k)).collect();
        keys.extend(top.keys().map(String::as_str).filter(|k| !matches!(*k, "now" | "messages")));
        for k in keys {
            out.push_str(&str_text(k));
            out.push(':');
            write_value(&top[k], &mut out);
            out.push(',');
        }
        out.push_str("\"aircraft\":[\n");

        for (i, env) in envelopes.iter().enumerate() {
            let base = format!("/aircraft/{i}/");
            let mut members: BTreeMap<String, String> = BTreeMap::new();
            for (k, v) in &env.payload.extensions {
                if let Some(rest) = k.strip_prefix(&base) {
                    if rest.contains('/') {
                        return Err(fail(k, "extension below an entry key"));
                    }
                    members.insert(unesc(rest), value_text(v));
                } else if k.starts_with("/aircraft/") {
                    return Err(fail(k, "extension for another entry"));
                }
            }
            for k in ["hex", "alt_geom", "gs", "track"] {
                if members.contains_key(k) {
                    return Err(fail(&format!("{base}{k}"), "a mapped field is rebuilt from its primitive"));
                }
            }
            let Some(id) = env.identity.crosswalk.iter().find(|c| c.system == "adsb") else {
                return Err(fail("/identity/crosswalk", "no adsb native ID"));
            };
            members.insert("hex".into(), str_text(&id.native_id));

            if let Tri::Present(s) = &env.space {
                if s.datum != Tri::Present("WGS84".into()) {
                    return Err(fail("/space/datum", "aircraft.json positions are written as WGS84"));
                }
                if let Tri::Present(pos) = &s.position {
                    members.insert("lat".into(), num_text(pos.lat_deg));
                    members.insert("lon".into(), num_text(pos.lon_deg));
                }
                match &s.altitude {
                    Tri::Present(a) if a.reference == Tri::Present("HAE".into()) => {
                        let ft = inverse(a.value_m, M_PER_FT)
                            .ok_or_else(|| fail("/space/altitude", "not a value in feet"))?;
                        members.insert("alt_geom".into(), num_text(ft));
                    }
                    Tri::Present(_) => return Err(fail("/space/altitude/reference", "alt_geom is HAE")),
                    Tri::Unknown => {
                        members.insert("alt_geom".into(), "null".into());
                    }
                    Tri::Absent => {}
                }
                match &s.speed_mps {
                    Tri::Present(v) => {
                        let kn =
                            inverse(*v, MPS_PER_KN).ok_or_else(|| fail("/space/speed_mps", "not a value in knots"))?;
                        members.insert("gs".into(), num_text(kn));
                    }
                    Tri::Unknown => {
                        members.insert("gs".into(), "null".into());
                    }
                    Tri::Absent => {}
                }
                match &s.course {
                    Tri::Present(c) if c.reference == Tri::Present("true".into()) => {
                        members.insert("track".into(), num_text(c.value_deg));
                    }
                    Tri::Present(_) => return Err(fail("/space/course/reference", "track is true")),
                    Tri::Unknown => {
                        members.insert("track".into(), "null".into());
                    }
                    Tri::Absent => {}
                }
            }
            if let Tri::Present(t) = env.time.observed_at {
                let now = now_ns.ok_or_else(|| fail("/now", "observed_at needs now to rebuild seen_pos"))?;
                let seen = now.checked_sub(t.total_ns()).ok_or_else(|| fail("/time/observed_at", "after now"))?;
                members.insert("seen_pos".into(), ns_text(seen));
            }

            if i > 0 {
                out.push_str(",\n");
            }
            out.push('{');
            let mut order: Vec<&str> = ENTRY_ORDER.iter().copied().filter(|k| members.contains_key(*k)).collect();
            order.extend(members.keys().map(String::as_str).filter(|k| !ENTRY_ORDER.contains(k)));
            for (j, k) in order.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                out.push_str(&str_text(k));
                out.push(':');
                out.push_str(&members[*k]);
            }
            out.push('}');
        }
        out.push_str("\n]}\n");
        Ok(out.into_bytes())
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let doc = parse(src)?;
        let spelled_in = |prefix: &str| -> Vec<String> {
            doc.spelled
                .iter()
                .filter(|(p, _)| p == prefix || p.starts_with(&format!("{prefix}/")))
                .map(|(p, raw)| format!("{}={raw}", &p[prefix.len()..]))
                .collect()
        };
        let top_keys: Vec<String> = doc
            .top
            .iter()
            .map(|(k, v)| if k == "aircraft" { esc(k) } else { format!("{}{}", esc(k), keys_desc(v)) })
            .collect();
        let top_spelled: Vec<String> = doc
            .spelled
            .iter()
            .filter(|(p, _)| !p.starts_with("/aircraft/"))
            .map(|(p, raw)| format!("{p}={raw}"))
            .collect();
        let mut out = vec![(
            String::new(),
            format!("keys {}; whitespace {:?}; spelled {:?}", top_keys.join(","), doc.ws, top_spelled),
        )];
        for (k, v) in &doc.top {
            if k != "aircraft" {
                out.push((format!("/{}", esc(k)), value_text(&to_value(v))));
                continue;
            }
            for (i, (members, _)) in doc.entries.iter().enumerate() {
                let base = format!("/aircraft/{i}");
                out.push((
                    base.clone(),
                    format!("keys {}; spelled {:?}", keys_desc(&Node::Obj(members.clone())), spelled_in(&base)),
                ));
                for (mk, mv) in members {
                    out.push((format!("{base}/{}", esc(mk)), value_text(&to_value(mv))));
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_text_is_exact_or_named() {
        assert_eq!(norm("1.50"), norm("1.5"));
        assert_eq!(norm("1.5e2"), norm("150"));
        assert_eq!(norm("-0"), norm("0.000"));
        assert_ne!(norm("0.10000000000000001"), norm(&num_text(0.1)));
        assert_eq!(num_text(35000.0), "35000");
        assert_eq!(num_text(-0.0), "0");
        assert_eq!(num_text(1e-7), "0.0000001");
    }

    #[test]
    fn observed_at_is_exact_decimal_subtraction() {
        let now = decimal_ns("1797379200.5").unwrap();
        let seen = decimal_ns("0.4").unwrap();
        assert_eq!(Instant::from_total_ns(now - seen), Instant::new(1_797_379_200, 100_000_000));
        assert_eq!(decimal_ns("0.0000000001"), None, "finer than 1 ns");
        assert_eq!(decimal_ns("1e2"), Some(100 * NS_PER_S));
        assert_eq!(decimal_ns("-1"), None);
        assert_eq!(ns_text(100_000_000), "0.1");
        assert_eq!(ns_text(3 * NS_PER_S), "3");
    }

    #[test]
    fn unit_conversions_come_back_exactly() {
        for kn in [0.0, 0.1, 12.4, 451.3, 999.9, 123.456_789] {
            assert_eq!(inverse(kn * MPS_PER_KN, MPS_PER_KN), Some(kn), "{kn} kn");
        }
        for ft in [-1200.0, 0.0, 25.0, 35650.0, 45000.0] {
            assert_eq!(inverse(ft * M_PER_FT, M_PER_FT), Some(ft), "{ft} ft");
        }
    }

    #[test]
    fn pointers_escape_keys() {
        assert_eq!(esc("a/b~c"), "a~1b~0c");
        assert_eq!(unesc("a~1b~0c"), "a/b~c");
    }

    #[test]
    fn bad_documents_quarantine_with_reasons() {
        let ctx = Context {
            received_at: Tri::Unknown,
            marking: Value::Null,
            st0102: None,
            sensor_sites: Default::default(),
            mavlink_clocks: Default::default(),
            sapient_nodes: Default::default(),
        };
        for (src, code) in [
            (&b"{\"now\":1,\"aircraft\":[]}"[..], ReasonCode::EmptyValue),
            (b"{\"now\":-1,\"aircraft\":[{\"hex\":\"abcdef\"}]}", ReasonCode::OutOfRange),
            (b"{\"now\":1.00000000000000001,\"aircraft\":[{\"hex\":\"abcdef\"}]}", ReasonCode::OutOfRange),
            (b"{\"aircraft\":[", ReasonCode::NotJson),
            (b"[]", ReasonCode::NotObject),
        ] {
            let r = Adsb.decode(src, &ctx).expect_err("quarantined");
            assert!(r.iter().any(|r| r.code == code), "{}: {r:?}", String::from_utf8_lossy(src));
        }
    }

    /// One bad aircraft is quarantined alone, with its own bytes and reasons under its own
    /// pointer; the good aircraft beside it still decodes.
    #[test]
    fn a_bad_aircraft_is_quarantined_alone() {
        let ctx = Context {
            received_at: Tri::Unknown,
            marking: Value::Null,
            st0102: None,
            sensor_sites: Default::default(),
            mavlink_clocks: Default::default(),
            sapient_nodes: Default::default(),
        };
        for (bad, code) in [
            (&br#"{"hex":"abc"}"#[..], ReasonCode::BadFormat),
            (br#"{"hex":"abcdef","hex":"abcdef"}"#, ReasonCode::Duplicate),
            (br#"{"hex":"abcdef","lat":1.00000000000000001,"lon":2}"#, ReasonCode::OutOfRange),
            (br#"{"hex":"abcdef","track":360}"#, ReasonCode::OutOfRange),
            (b"7", ReasonCode::NotObject),
        ] {
            let mut src = br#"{"now":1,"aircraft":[{"hex":"a00001"},"#.to_vec();
            src.extend_from_slice(bad);
            src.extend_from_slice(br#"]}"#);
            let units = Adsb.decode(&src, &ctx).expect("the document is read");
            assert_eq!(units.len(), 2, "{}", String::from_utf8_lossy(&src));
            assert!(matches!(units[0], Decoded::Envelope(_)), "the good aircraft decodes");
            let Decoded::Quarantined { raw, reasons } = &units[1] else { panic!("the bad aircraft is quarantined") };
            assert_eq!(raw, bad, "the quarantine keeps the aircraft's own bytes");
            assert!(reasons.iter().any(|r| r.code == code), "{reasons:?}");
            assert!(reasons.iter().all(|r| entry_index(&r.path) == Some(1)), "{reasons:?}");
        }
    }
}
