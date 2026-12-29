//! AIS over NMEA: `!AIVDM` / `!AIVDO` sentences carrying ITU-R M.1371 messages 1, 2, 3
//! (class A position report), 5 (static and voyage data) and 18 (class B position report).
//!
//! A position report does not carry the ship's name. A class A ship sends it in message 5 and a
//! class B one in message 24 part A, so the transport reads each message into [`Names`] before
//! decoding it, and a position takes the name its MMSI sent last (`/ship/name`).
//!
//! One source unit is one AIS message: one sentence, or several fragments in order. Fields
//! are laid out as ITU-R M.1371-5 Annex 8 defines them; the sentence wrapper and the 6-bit
//! payload armoring follow the public gpsd AIVDM/AIVDO protocol description.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Course, Position, Space};
use pidgin_core::{Envelope, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::bits::{BitReader, BitWriter};
use crate::build::{self, Record, reason};
use crate::fields::{self, FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Ais;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "ITU-R M.1371-5, Technical characteristics for an automatic identification system (Annex 8: message formats)",
        url: "https://www.itu.int/rec/R-REC-M.1371",
    },
    PublicSpec { title: "gpsd, AIVDM/AIVDO protocol decoding", url: "https://gpsd.gitlab.io/gpsd/AIVDM.html" },
];

/// Raw lat/lon units: 1/10000 minute = 1/600000 degree.
const LATLON_PER_DEG: f64 = 600_000.0;
const LAT_NA: i64 = 91 * 600_000;
const LON_NA: i64 = 181 * 600_000;
const SPEED_NA: i64 = 1023;
const COURSE_NA: i64 = 3600;
/// Metres per second in one knot (1852 m per nautical mile).
const MPS_PER_KN: f64 = 1852.0 / 3600.0;

#[derive(Clone, Copy)]
enum Kind {
    U(usize),
    I(usize),
    /// 6-bit text, this many bits.
    T(usize),
}
use Kind::{I, T, U};

type Layout = &'static [(&'static str, Kind)];

const POSITION_A: Layout = &[
    ("type", U(6)),
    ("repeat", U(2)),
    ("mmsi", U(30)),
    ("status", U(4)),
    ("turn", I(8)),
    ("speed", U(10)),
    ("accuracy", U(1)),
    ("lon", I(28)),
    ("lat", I(27)),
    ("course", U(12)),
    ("heading", U(9)),
    ("second", U(6)),
    ("maneuver", U(2)),
    ("spare", U(3)),
    ("raim", U(1)),
    ("radio", U(19)),
];

const STATIC_VOYAGE: Layout = &[
    ("type", U(6)),
    ("repeat", U(2)),
    ("mmsi", U(30)),
    ("ais_version", U(2)),
    ("imo", U(30)),
    ("callsign", T(42)),
    ("shipname", T(120)),
    ("shiptype", U(8)),
    ("to_bow", U(9)),
    ("to_stern", U(9)),
    ("to_port", U(6)),
    ("to_starboard", U(6)),
    ("epfd", U(4)),
    ("month", U(4)),
    ("day", U(5)),
    ("hour", U(5)),
    ("minute", U(6)),
    ("draught", U(8)),
    ("destination", T(120)),
    ("dte", U(1)),
    ("spare", U(1)),
];

const POSITION_B: Layout = &[
    ("type", U(6)),
    ("repeat", U(2)),
    ("mmsi", U(30)),
    ("reserved", U(8)),
    ("speed", U(10)),
    ("accuracy", U(1)),
    ("lon", I(28)),
    ("lat", I(27)),
    ("course", U(12)),
    ("heading", U(9)),
    ("second", U(6)),
    ("regional", U(2)),
    ("cs", U(1)),
    ("display", U(1)),
    ("dsc", U(1)),
    ("band", U(1)),
    ("msg22", U(1)),
    ("assigned", U(1)),
    ("raim", U(1)),
    ("radio", U(20)),
];

fn layout(msg_type: u64) -> Option<Layout> {
    match msg_type {
        1..=3 => Some(POSITION_A),
        5 => Some(STATIC_VOYAGE),
        18 => Some(POSITION_B),
        _ => None,
    }
}

fn bits(l: Layout) -> usize {
    l.iter()
        .map(|(_, k)| match k {
            U(n) | I(n) | T(n) => *n,
        })
        .sum()
}

const NA: Means = Means::Unknown;

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/sentences/*/talker",
        target: Target::Passthrough,
        meaning: "Talker and sentence: AIVDM (other ships) or AIVDO (own ship), with any two-letter talker",
        specials: &[special("other", Means::Rejected, "Only *VDM and *VDO sentences carry AIS messages")],
    },
    FieldRule {
        pointer: "/sentences/*/total",
        target: Target::Framing,
        meaning: "Number of fragments in this message, 1 to 9",
        specials: &[special("mismatch", Means::Rejected, "Fragments out of order, missing or with different totals")],
    },
    FieldRule {
        pointer: "/sentences/*/number",
        target: Target::Framing,
        meaning: "Fragment number, 1 to total",
        specials: &[],
    },
    FieldRule {
        pointer: "/sentences/*/seq_id",
        target: Target::Passthrough,
        meaning: "Sequential message ID tying fragments together, 0 to 9",
        specials: &[special("empty", Means::Absent, "Usual for one-fragment messages; the extension is omitted")],
    },
    FieldRule {
        pointer: "/sentences/*/channel",
        target: Target::Passthrough,
        meaning: "Radio channel: A, B, 1 or 2",
        specials: &[special("empty", Means::Absent, "Channel not reported; the extension is omitted")],
    },
    FieldRule {
        pointer: "/sentences/*/payload_chars",
        target: Target::Passthrough,
        meaning: "Armored payload characters in this fragment: where the sender split the message",
        specials: &[],
    },
    FieldRule {
        pointer: "/sentences/*/fill",
        target: Target::Framing,
        meaning: "Fill bits after the payload, 0 to 5; rebuilt from the message length",
        specials: &[special(
            "other",
            Means::Rejected,
            "Fill on a non-final fragment, or a payload length that does not match the message type",
        )],
    },
    FieldRule {
        pointer: "/sentences/*/checksum",
        target: Target::Framing,
        meaning: "XOR of the characters between ! and *, two hex digits",
        specials: &[special("mismatch", Means::Rejected, "A checksum that does not match quarantines the message")],
    },
    FieldRule {
        pointer: "/sentences/*/end",
        target: Target::Passthrough,
        meaning: "Line terminator after the sentence: CR LF or LF",
        specials: &[special("missing", Means::Absent, "Last line with no terminator; the extension is omitted")],
    },
    FieldRule {
        pointer: "/padding",
        target: Target::Framing,
        meaning: "Value of the fill bits after the message; senders should send zeros and the encoder writes zeros",
        specials: &[special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")],
    },
    FieldRule {
        pointer: "/msg/type",
        target: Target::Passthrough,
        meaning: "Message type: 1, 2, 3 (class A position), 5 (static and voyage), 18 (class B position)",
        specials: &[
            special(
                "24",
                Means::Rejected,
                "Class B static data: part A is read for the ship's name before decoding (Names), never a record",
            ),
            special("other", Means::Rejected, "Other message types are not supported by this adapter"),
        ],
    },
    FieldRule {
        pointer: "/msg/repeat",
        target: Target::Passthrough,
        meaning: "Repeat indicator, 0 to 3",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/mmsi",
        target: Target::Primitive("identity.native_id"),
        meaning: "MMSI, 30 bits, written as a decimal string; entity ID is ais:<mmsi>",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/status",
        target: Target::Passthrough,
        meaning: "Navigational status, 0 to 15 (types 1-3)",
        specials: &[special("15", NA, "Not defined (default)")],
    },
    FieldRule {
        pointer: "/msg/turn",
        target: Target::Passthrough,
        meaning: "Rate of turn indicator, signed (types 1-3)",
        specials: &[
            special("-128", NA, "No turn information available (default)"),
            special("127", Means::Value, "Turning right at more than 5 degrees per 30 s, no rate sensor"),
            special("-127", Means::Value, "Turning left at more than 5 degrees per 30 s, no rate sensor"),
        ],
    },
    FieldRule {
        pointer: "/msg/speed",
        target: Target::Primitive("space.speed"),
        meaning: "Speed over ground, 1/10 knot, converted to m/s",
        specials: &[
            special("1023", NA, "Not available"),
            special(
                "1022",
                NA,
                "102.2 knots or more: a lower bound, not a value, so speed is unknown and the raw 1022 rides in extensions",
            ),
        ],
    },
    FieldRule {
        pointer: "/msg/accuracy",
        target: Target::Passthrough,
        meaning: "Position accuracy flag: 1 better than 10 m, 0 worse than 10 m (a bound, not a CEP)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/lon",
        target: Target::Primitive("space.position"),
        meaning: "Longitude, 1/10000 minute, WGS84",
        specials: &[
            special("108600000", NA, "181 degrees: not available. Position is unknown"),
            special(
                "one side",
                NA,
                "If only one of lat and lon is not available, position is unknown and both raw values ride in extensions",
            ),
            special("other", Means::Rejected, "Beyond +-180 degrees and not 181"),
        ],
    },
    FieldRule {
        pointer: "/msg/lat",
        target: Target::Primitive("space.position"),
        meaning: "Latitude, 1/10000 minute, WGS84",
        specials: &[
            special("54600000", NA, "91 degrees: not available. Position is unknown"),
            special("other", Means::Rejected, "Beyond +-90 degrees and not 91"),
        ],
    },
    FieldRule {
        pointer: "/msg/course",
        target: Target::Primitive("space.course"),
        meaning: "Course over ground, 1/10 degree, true north",
        specials: &[
            special("3600", NA, "Not available"),
            special("other", Means::Rejected, "3601 to 4095 are not used"),
        ],
    },
    FieldRule {
        pointer: "/msg/heading",
        target: Target::Passthrough,
        meaning: "True heading, degrees, 0 to 359 (no envelope primitive for heading)",
        specials: &[special("511", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/second",
        target: Target::Passthrough,
        meaning: "UTC second when the report was made. Only the second, so time.observed_at is unknown: a full time is never inferred",
        specials: &[
            special("60", NA, "Time stamp not available"),
            special("61", Means::Value, "Positioning system in manual input mode"),
            special("62", Means::Value, "Electronic position fixing system in estimated (dead reckoning) mode"),
            special("63", Means::Value, "Positioning system inoperative"),
        ],
    },
    FieldRule {
        pointer: "/msg/maneuver",
        target: Target::Passthrough,
        meaning: "Special manoeuvre indicator (types 1-3)",
        specials: &[special("0", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/spare",
        target: Target::Passthrough,
        meaning: "Spare bits, carried as sent",
        specials: &[],
    },
    FieldRule { pointer: "/msg/raim", target: Target::Passthrough, meaning: "RAIM flag", specials: &[] },
    FieldRule {
        pointer: "/msg/radio",
        target: Target::Passthrough,
        meaning: "Communication state (types 1-3: 19 bits, type 18: 20 bits)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/reserved",
        target: Target::Passthrough,
        meaning: "Regional reserved bits (type 18)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/regional",
        target: Target::Passthrough,
        meaning: "Regional reserved bits (type 18)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/cs",
        target: Target::Passthrough,
        meaning: "Class B unit flag (type 18)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/display",
        target: Target::Passthrough,
        meaning: "Display flag (type 18)",
        specials: &[],
    },
    FieldRule { pointer: "/msg/dsc", target: Target::Passthrough, meaning: "DSC flag (type 18)", specials: &[] },
    FieldRule { pointer: "/msg/band", target: Target::Passthrough, meaning: "Band flag (type 18)", specials: &[] },
    FieldRule {
        pointer: "/msg/msg22",
        target: Target::Passthrough,
        meaning: "Message 22 flag (type 18)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/assigned",
        target: Target::Passthrough,
        meaning: "Assigned mode flag (type 18)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/ais_version",
        target: Target::Passthrough,
        meaning: "AIS version indicator (type 5)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msg/imo",
        target: Target::Passthrough,
        meaning: "IMO number (type 5)",
        specials: &[special("0", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/callsign",
        target: Target::Passthrough,
        meaning: "Call sign, 7 six-bit characters, carried with its @ padding (type 5)",
        specials: &[special("@@@@@@@", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/shipname",
        target: Target::Passthrough,
        meaning: "Vessel name, 20 six-bit characters, carried with its @ padding (type 5)",
        specials: &[special("@@@@@@@@@@@@@@@@@@@@", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/shiptype",
        target: Target::Passthrough,
        meaning: "Type of ship and cargo (type 5)",
        specials: &[special("0", NA, "Not available or no ship")],
    },
    FieldRule {
        pointer: "/msg/to_bow",
        target: Target::Passthrough,
        meaning: "Metres from reference point to bow (type 5)",
        specials: &[special("0", NA, "Not available"), special("511", Means::Value, "511 m or more")],
    },
    FieldRule {
        pointer: "/msg/to_stern",
        target: Target::Passthrough,
        meaning: "Metres from reference point to stern (type 5)",
        specials: &[special("0", NA, "Not available"), special("511", Means::Value, "511 m or more")],
    },
    FieldRule {
        pointer: "/msg/to_port",
        target: Target::Passthrough,
        meaning: "Metres from reference point to port (type 5)",
        specials: &[special("0", NA, "Not available"), special("63", Means::Value, "63 m or more")],
    },
    FieldRule {
        pointer: "/msg/to_starboard",
        target: Target::Passthrough,
        meaning: "Metres from reference point to starboard (type 5)",
        specials: &[special("0", NA, "Not available"), special("63", Means::Value, "63 m or more")],
    },
    FieldRule {
        pointer: "/msg/epfd",
        target: Target::Passthrough,
        meaning: "Type of position fixing device (type 5)",
        specials: &[special("0", NA, "Undefined (default)")],
    },
    FieldRule {
        pointer: "/msg/month",
        target: Target::Passthrough,
        meaning: "ETA month, UTC (type 5)",
        specials: &[special("0", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/day",
        target: Target::Passthrough,
        meaning: "ETA day, UTC (type 5)",
        specials: &[special("0", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/hour",
        target: Target::Passthrough,
        meaning: "ETA hour, UTC (type 5)",
        specials: &[special("24", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/minute",
        target: Target::Passthrough,
        meaning: "ETA minute, UTC (type 5)",
        specials: &[special("60", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/draught",
        target: Target::Passthrough,
        meaning: "Maximum present static draught, 1/10 m (type 5)",
        specials: &[special("0", NA, "Not available"), special("255", Means::Value, "25.5 m or more")],
    },
    FieldRule {
        pointer: "/msg/destination",
        target: Target::Passthrough,
        meaning: "Destination, 20 six-bit characters, carried with its @ padding (type 5)",
        specials: &[special("@@@@@@@@@@@@@@@@@@@@", NA, "Not available")],
    },
    FieldRule {
        pointer: "/msg/dte",
        target: Target::Passthrough,
        meaning: "Data terminal equipment ready: 0 ready, 1 not ready (type 5)",
        specials: &[special("1", Means::Value, "Not ready (default)")],
    },
    FieldRule {
        pointer: "/ship/name",
        target: Target::Passthrough,
        meaning: "Not in this message: the name in the latest type 5 or type 24 part A message from the same MMSI earlier in the feed, without its padding (types 1-3 and 18). TAK shows it as the callsign",
        specials: &[special(
            "missing",
            Means::Absent,
            "No name heard from this MMSI yet, or its latest was not available",
        )],
    },
];

/// One sentence of the wrapper.
#[derive(Debug, Clone, PartialEq)]
struct Sentence {
    talker: String,
    seq_id: String,
    channel: String,
    payload: String,
    fill: u8,
    checksum: String,
    end: String,
}

/// A decoded field value: an integer or 6-bit text.
#[derive(Debug, Clone, PartialEq)]
enum Raw {
    Int(i64),
    Text(String),
}

impl Raw {
    fn json(&self) -> Value {
        match self {
            Raw::Int(n) => Value::from(*n),
            Raw::Text(s) => Value::from(s.clone()),
        }
    }
    fn text(&self) -> String {
        match self {
            Raw::Int(n) => n.to_string(),
            Raw::Text(s) => format!("{s:?}"),
        }
    }
}

struct Parsed {
    sentences: Vec<Sentence>,
    msg: Vec<(&'static str, Raw)>,
    /// Value of the fill bits after the message. Expected zero; rebuilt as zero.
    padding: u64,
}

impl Parsed {
    fn int(&self, name: &str) -> i64 {
        self.msg.iter().find(|(n, _)| *n == name).map_or(0, |(_, v)| if let Raw::Int(i) = v { *i } else { 0 })
    }
}

const SIXBIT_TEXT: &[u8; 64] = b"@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_ !\"#$%&'()*+,-./0123456789:;<=>?";

fn checksum(body: &[u8]) -> String {
    format!("{:02X}", body.iter().fold(0u8, |a, b| a ^ b))
}

fn split_lines(src: &[u8]) -> Vec<(&[u8], &'static str)> {
    let mut out = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        match rest.iter().position(|&b| b == b'\n') {
            Some(i) if i > 0 && rest[i - 1] == b'\r' => {
                out.push((&rest[..i - 1], "\r\n"));
                rest = &rest[i + 1..];
            }
            Some(i) => {
                out.push((&rest[..i], "\n"));
                rest = &rest[i + 1..];
            }
            None => {
                out.push((rest, ""));
                rest = &[];
            }
        }
    }
    out
}

fn parse_sentence(line: &[u8], end: &str, p: &str) -> Result<Sentence, Reason> {
    if line.first() == Some(&b'\\') {
        return Err(reason(ReasonCode::BadFormat, p, "NMEA tag blocks are not supported by this adapter"));
    }
    let text = std::str::from_utf8(line).map_err(|_| reason(ReasonCode::BadFormat, p, "not ASCII"))?;
    let body = text.strip_prefix('!').ok_or_else(|| reason(ReasonCode::BadFormat, p, "a sentence starts with !"))?;
    let (body, cs) =
        body.rsplit_once('*').ok_or_else(|| reason(ReasonCode::BadFormat, p, "a sentence ends with *<checksum>"))?;
    if cs.len() != 2 || !cs.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(reason(ReasonCode::BadFormat, &format!("{p}/checksum"), "checksum is two hex digits"));
    }
    if !cs.eq_ignore_ascii_case(&checksum(body.as_bytes())) {
        return Err(reason(
            ReasonCode::BadFormat,
            &format!("{p}/checksum"),
            format!("checksum {cs} does not match {}", checksum(body.as_bytes())),
        ));
    }
    let parts: Vec<&str> = body.split(',').collect();
    let [talker, _total, _number, seq_id, channel, payload, fill] = parts[..] else {
        return Err(reason(
            ReasonCode::BadFormat,
            p,
            format!("expected 7 comma-separated fields, found {}", parts.len()),
        ));
    };
    let ok_talker = talker.len() == 5
        && talker.as_bytes()[..2].iter().all(u8::is_ascii_alphanumeric)
        && matches!(&talker[2..], "VDM" | "VDO");
    if !ok_talker {
        return Err(reason(
            ReasonCode::NotAllowedValue,
            &format!("{p}/talker"),
            format!("{talker:?} is not *VDM or *VDO"),
        ));
    }
    let ok_seq = seq_id.is_empty() || (seq_id.len() == 1 && seq_id.as_bytes()[0].is_ascii_digit());
    if !ok_seq {
        return Err(reason(ReasonCode::BadFormat, &format!("{p}/seq_id"), "sequential ID is empty or one digit"));
    }
    if !matches!(channel, "" | "A" | "B" | "1" | "2") {
        return Err(reason(ReasonCode::NotAllowedValue, &format!("{p}/channel"), format!("channel {channel:?}")));
    }
    let fill = match fill.as_bytes() {
        [d @ b'0'..=b'5'] => d - b'0',
        _ => return Err(reason(ReasonCode::BadFormat, &format!("{p}/fill"), "fill bits are one digit, 0 to 5")),
    };
    Ok(Sentence {
        talker: talker.to_owned(),
        seq_id: seq_id.to_owned(),
        channel: channel.to_owned(),
        payload: payload.to_owned(),
        fill,
        checksum: cs.to_owned(),
        end: end.to_owned(),
    })
}

/// The sentences of one message and its armored payload's bits, fill bits included.
fn unpack(src: &[u8]) -> Result<(Vec<Sentence>, BitWriter), Vec<Reason>> {
    let lines = split_lines(src);
    if lines.is_empty() || lines.len() > 9 {
        return Err(vec![reason(
            ReasonCode::BadFormat,
            "",
            format!("a message has 1 to 9 sentences, found {}", lines.len()),
        )]);
    }
    let total = lines.len();
    let mut sentences = Vec::with_capacity(total);
    let mut reasons = Vec::new();
    for (i, (line, end)) in lines.iter().enumerate() {
        let p = format!("/sentences/{i}");
        if i + 1 < total && end.is_empty() {
            reasons.push(reason(
                ReasonCode::BadFormat,
                &format!("{p}/end"),
                "only the last sentence may end without a line terminator",
            ));
        }
        match parse_sentence(line, end, &p) {
            Ok(s) => {
                // Total and number are checked here, against the line count, not trusted.
                let fields: Vec<&str> = std::str::from_utf8(line).unwrap_or_default().split(',').collect();
                if fields.get(1) != Some(&total.to_string().as_str())
                    || fields.get(2) != Some(&(i + 1).to_string().as_str())
                {
                    reasons.push(reason(
                        ReasonCode::BadFormat,
                        &format!("{p}/total"),
                        format!("expected fragment {} of {total}", i + 1),
                    ));
                }
                if i + 1 < total && s.fill != 0 {
                    reasons.push(reason(
                        ReasonCode::BadFormat,
                        &format!("{p}/fill"),
                        "only the last fragment has fill bits",
                    ));
                }
                if let Some(first) = sentences.first().map(|f: &Sentence| f.seq_id.clone())
                    && first != s.seq_id
                {
                    reasons.push(reason(
                        ReasonCode::BadFormat,
                        &format!("{p}/seq_id"),
                        "fragments of one message share a sequential ID",
                    ));
                }
                sentences.push(s);
            }
            Err(r) => reasons.push(r),
        }
    }
    if !reasons.is_empty() {
        return Err(reasons);
    }

    let mut packed = BitWriter::new();
    for (i, s) in sentences.iter().enumerate() {
        for c in s.payload.bytes() {
            let v = match c {
                48..=87 => c - 48,
                96..=119 => c - 56,
                _ => {
                    return Err(vec![reason(
                        ReasonCode::BadFormat,
                        &format!("/sentences/{i}/payload"),
                        format!("{:?} is not a payload armoring character", c as char),
                    )]);
                }
            };
            packed.u(u64::from(v), 6);
        }
    }
    Ok((sentences, packed))
}

fn parse(src: &[u8]) -> Result<Parsed, Vec<Reason>> {
    let (sentences, packed) = unpack(src)?;
    let fill = usize::from(sentences.last().map_or(0, |s| s.fill));
    let all_bits = packed.len_bits();
    let len = all_bits.saturating_sub(fill);
    let data = packed.into_bytes();
    let mut r = BitReader::new(&data, len);
    let msg_type = BitReader::new(&data, len).u(6).unwrap_or(0);
    let Some(layout) = layout(msg_type) else {
        return Err(vec![reason(
            ReasonCode::NotAllowedValue,
            "/msg/type",
            format!(
                "message type {msg_type} is no record: only 1, 2, 3, 5 and 18 are (24 is read for the ship's name)"
            ),
        )]);
    };
    if len != bits(layout) {
        return Err(vec![reason(
            ReasonCode::BadFormat,
            "/sentences",
            format!("type {msg_type} has {} bits, the payload has {len}", bits(layout)),
        )]);
    }
    let mut msg = Vec::with_capacity(layout.len());
    for (name, kind) in layout {
        let v = match kind {
            U(n) => r.u(*n).map(|v| Raw::Int(v as i64)),
            I(n) => r.i(*n).map(Raw::Int),
            T(n) => text(&mut r, *n).map(Raw::Text),
        };
        msg.push((
            *name,
            v.ok_or_else(|| vec![reason(ReasonCode::BadFormat, &format!("/msg/{name}"), "payload too short")])?,
        ));
    }
    let mut tail = BitReader::new(&data, all_bits);
    let _ = tail.skip(len);
    let padding = if fill == 0 { 0 } else { tail.u(fill).unwrap_or(0) };
    Ok(Parsed { sentences, msg, padding })
}

/// `bits` of 6-bit text.
fn text(r: &mut BitReader, bits: usize) -> Option<String> {
    (0..bits / 6).map(|_| r.u(6).map(|c| SIXBIT_TEXT[c as usize] as char)).collect()
}

/// Each ship's name by MMSI, from the static messages (5, and 24 part A) in the feed so far. The
/// latest one stands: a name sent as not available clears the one before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names(BTreeMap<u64, String>);

impl Names {
    /// Ships held at once. Anyone can transmit any MMSI, so a feed must not be able to fill a
    /// small node's memory; past this many, a new ship goes unnamed.
    const MOST: usize = 100_000;

    /// Read one source unit. Anything but a whole static message leaves the names alone.
    pub fn read(&mut self, unit: &[u8]) {
        if let Some((mmsi, name)) = static_name(unit) {
            if name.is_empty() {
                self.0.remove(&mmsi);
            } else if self.0.len() < Self::MOST || self.0.contains_key(&mmsi) {
                self.0.insert(mmsi, name);
            }
        }
    }
}

/// The MMSI and name in a type 5 or type 24 part A message. AIS text ends at its first `@`.
fn static_name(unit: &[u8]) -> Option<(u64, String)> {
    // Every other adapter's units come this way too.
    if unit.first() != Some(&b'!') {
        return None;
    }
    let (sentences, packed) = unpack(unit).ok()?;
    let len = packed.len_bits().checked_sub(usize::from(sentences.last()?.fill))?;
    let data = packed.into_bytes();
    let mut r = BitReader::new(&data, len);
    let msg_type = r.u(6)?;
    r.skip(2)?; // repeat
    let mmsi = r.u(30)?;
    match (msg_type, len) {
        (5, 424) => r.skip(2 + 30 + 42)?, // AIS version, IMO number, call sign
        // Part A is 160 bits; many units send 168, 8 of them spare.
        (24, 160 | 168) if r.u(2)? == 0 => {}
        _ => return None,
    }
    let name = text(&mut r, 120)?;
    Some((mmsi, name.split('@').next().unwrap_or_default().trim_end().to_owned()))
}

impl Adapter for Ais {
    fn id(&self) -> &'static str {
        "ais"
    }
    fn content_type(&self) -> &'static str {
        "text/plain"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/ais.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let parsed = parse(src)?;
        let mut ext = BTreeMap::new();
        for (i, s) in parsed.sentences.iter().enumerate() {
            let p = |k: &str| format!("/sentences/{i}/{k}");
            ext.insert(p("talker"), Value::from(s.talker.clone()));
            for (k, v) in [("seq_id", &s.seq_id), ("channel", &s.channel), ("end", &s.end)] {
                if !v.is_empty() {
                    ext.insert(p(k), Value::from(v.clone()));
                }
            }
            ext.insert(p("payload_chars"), Value::from(s.payload.len()));
        }
        let mapped = ["mmsi", "lat", "lon", "speed", "course"];
        for (name, v) in &parsed.msg {
            if !mapped.contains(name) {
                ext.insert(format!("/msg/{name}"), v.json());
            }
        }
        let mut reasons = Vec::new();
        let msg_type = parsed.int("type");
        let mmsi = parsed.int("mmsi");
        let space = if msg_type == 5 {
            Tri::Absent
        } else {
            let (lat, lon) = (parsed.int("lat"), parsed.int("lon"));
            if lat != LAT_NA && lat.abs() > 90 * 600_000 {
                reasons.push(reason(
                    ReasonCode::OutOfRange,
                    "/msg/lat",
                    format!("{lat} is beyond 90 degrees and not 91"),
                ));
            }
            if lon != LON_NA && lon.abs() > 180 * 600_000 {
                reasons.push(reason(
                    ReasonCode::OutOfRange,
                    "/msg/lon",
                    format!("{lon} is beyond 180 degrees and not 181"),
                ));
            }
            let position = match (
                fields::means(FIELDS, "/msg/lat", &lat.to_string()),
                fields::means(FIELDS, "/msg/lon", &lon.to_string()),
            ) {
                (None, None) => Tri::Present(Position {
                    lat_deg: lat as f64 / LATLON_PER_DEG,
                    lon_deg: lon as f64 / LATLON_PER_DEG,
                }),
                (Some(Means::Unknown), Some(Means::Unknown)) => Tri::Unknown,
                _ => {
                    ext.insert("/msg/lat".into(), Value::from(lat));
                    ext.insert("/msg/lon".into(), Value::from(lon));
                    Tri::Unknown
                }
            };
            let speed = parsed.int("speed");
            let speed_mps = match fields::means(FIELDS, "/msg/speed", &speed.to_string()) {
                None => Tri::Present(speed as f64 / 10.0 * MPS_PER_KN),
                Some(_) => {
                    if speed != SPEED_NA {
                        ext.insert("/msg/speed".into(), Value::from(speed));
                    }
                    Tri::Unknown
                }
            };
            let course = parsed.int("course");
            let course = match course {
                0..COURSE_NA => {
                    Tri::Present(Course { value_deg: course as f64 / 10.0, reference: Tri::Present("true".into()) })
                }
                COURSE_NA => Tri::Unknown,
                _ => {
                    reasons.push(reason(ReasonCode::OutOfRange, "/msg/course", format!("{course} is not used")));
                    Tri::Unknown
                }
            };
            Tri::Present(Space {
                datum: Tri::Present("WGS84".into()),
                position,
                altitude: Tri::Absent,
                course,
                speed_mps,
            })
        };
        if !reasons.is_empty() {
            return Err(reasons);
        }
        if let Some(name) = ctx.ais_names.0.get(&(mmsi as u64)).filter(|_| msg_type != 5) {
            ext.insert("/ship/name".into(), Value::from(name.clone()));
        }
        let rec = Record {
            entity_id: format!("ais:{mmsi}"),
            kind: if msg_type == 5 { "platform" } else { "track" },
            native_id: mmsi.to_string(),
            observed_at: Tri::Unknown,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space,
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
            originator: Tri::Present(format!("ais:{mmsi}")),
            extensions: ext,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "an AIS message is one envelope")]);
        };
        let ext_int = |p: &str| -> Result<i64, Vec<Reason>> {
            build::ext(env, p)
                .and_then(Value::as_i64)
                .ok_or_else(|| vec![reason(ReasonCode::MissingRequired, p, "extension needed to rebuild")])
        };
        let msg_type = ext_int("/msg/type")?;
        let layout = layout(msg_type as u64)
            .ok_or_else(|| vec![reason(ReasonCode::NotAllowedValue, "/msg/type", "unsupported message type")])?;
        let mmsi: i64 = build::native_id(env, self.id())
            .map_err(|r| vec![r])?
            .parse()
            .map_err(|_| vec![reason(ReasonCode::BadFormat, "/identity/crosswalk", "MMSI is decimal")])?;
        let space = match &env.space {
            Tri::Present(s) => Some(s),
            _ => None,
        };
        let need_space = || vec![reason(ReasonCode::MissingRequired, "/space", "a position report needs space")];
        // A present value must encode to a real value of its field: not past the field's width
        // and not onto a sentinel, which a reader would take for "not available".
        let fit = |raw: i64, min: i64, max: i64, p: &str, what: &str| -> Result<Raw, Vec<Reason>> {
            if (min..=max).contains(&raw) {
                Ok(Raw::Int(raw))
            } else {
                Err(vec![reason(ReasonCode::OutOfRange, p, format!("{what} cannot be encoded as an AIS value"))])
            }
        };
        let mut w = BitWriter::new();
        for (name, kind) in layout {
            let v: Raw = match *name {
                "mmsi" => Raw::Int(mmsi),
                "lat" | "lon" => match &space.ok_or_else(need_space)?.position {
                    Tri::Present(p) => {
                        let (deg, max, ptr) = if *name == "lat" {
                            (p.lat_deg, 90 * 600_000, "/space/position/lat_deg")
                        } else {
                            (p.lon_deg, 180 * 600_000, "/space/position/lon_deg")
                        };
                        fit((deg * LATLON_PER_DEG).round() as i64, -max, max, ptr, &format!("{deg} degrees"))?
                    }
                    Tri::Unknown => Raw::Int(ext_int(&format!("/msg/{name}")).unwrap_or(if *name == "lat" {
                        LAT_NA
                    } else {
                        LON_NA
                    })),
                    Tri::Absent => return Err(need_space()),
                },
                "speed" => match &space.ok_or_else(need_space)?.speed_mps {
                    // 1022 means "102.2 knots or more" and 1023 "not available": a value stops at 1021.
                    Tri::Present(mps) => fit(
                        (mps / MPS_PER_KN * 10.0).round() as i64,
                        0,
                        SPEED_NA - 2,
                        "/space/speed_mps",
                        &format!("{mps} m/s"),
                    )?,
                    Tri::Unknown => Raw::Int(ext_int("/msg/speed").unwrap_or(SPEED_NA)),
                    Tri::Absent => return Err(need_space()),
                },
                "course" => match &space.ok_or_else(need_space)?.course {
                    Tri::Present(c) if c.reference == Tri::Present("true".into()) => {
                        let deg = c.value_deg;
                        // 359.95 and up round to 360.0, which is 0.0.
                        let tenths = (deg * 10.0).round() as i64;
                        fit(
                            if tenths == 3600 { 0 } else { tenths },
                            0,
                            COURSE_NA - 1,
                            "/space/course/value_deg",
                            &format!("{deg} degrees"),
                        )?
                    }
                    Tri::Present(_) => {
                        return Err(vec![reason(
                            ReasonCode::NotAllowedValue,
                            "/space/course/reference",
                            "AIS course is true",
                        )]);
                    }
                    Tri::Unknown => Raw::Int(COURSE_NA),
                    Tri::Absent => return Err(need_space()),
                },
                other => {
                    let p = format!("/msg/{other}");
                    match kind {
                        T(_) => Raw::Text(
                            build::ext(env, &p)
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    vec![reason(ReasonCode::MissingRequired, &p, "extension needed to rebuild")]
                                })?
                                .to_owned(),
                        ),
                        _ => Raw::Int(ext_int(&p)?),
                    }
                }
            };
            match (kind, v) {
                // Never write only the low bits of a value too wide for its field.
                (U(n), Raw::Int(i)) if i >= 0 && (*n >= 64 || (i as u64) >> n == 0) => w.u(i as u64, *n),
                (I(n), Raw::Int(i)) if *n >= 64 || (-(1i64 << (n - 1))..(1i64 << (n - 1))).contains(&i) => w.i(i, *n),
                (U(n) | I(n), Raw::Int(i)) => {
                    return Err(vec![reason(
                        ReasonCode::OutOfRange,
                        &format!("/msg/{name}"),
                        format!("{i} does not fit in {n} bits"),
                    )]);
                }
                (T(n), Raw::Text(s)) => {
                    let chars: Vec<u8> = s.bytes().collect();
                    if chars.len() * 6 != *n {
                        return Err(vec![reason(ReasonCode::BadFormat, &format!("/msg/{name}"), "wrong text length")]);
                    }
                    for c in chars {
                        let idx = SIXBIT_TEXT.iter().position(|&t| t == c).ok_or_else(|| {
                            vec![reason(ReasonCode::BadFormat, &format!("/msg/{name}"), "not 6-bit text")]
                        })?;
                        w.u(idx as u64, 6);
                    }
                }
                _ => return Err(vec![reason(ReasonCode::BadFormat, &format!("/msg/{name}"), "wrong kind")]),
            }
        }
        let fill = (6 - w.len_bits() % 6) % 6;
        w.u(0, fill);
        let len = w.len_bits();
        let data = w.into_bytes();
        let mut r = BitReader::new(&data, len);
        let armored: String = (0..len / 6)
            .map(|_| {
                let v = r.u(6).unwrap_or(0) as u8;
                (if v < 40 { v + 48 } else { v + 56 }) as char
            })
            .collect();

        let mut counts = Vec::new();
        while let Some(n) =
            build::ext(env, &format!("/sentences/{}/payload_chars", counts.len())).and_then(Value::as_u64)
        {
            counts.push(n as usize);
        }
        if counts.is_empty() || counts.iter().sum::<usize>() != armored.len() {
            return Err(vec![reason(
                ReasonCode::BadFormat,
                "/sentences",
                "fragment sizes do not add up to the payload",
            )]);
        }
        let mut out = Vec::new();
        let mut at = 0;
        let ext_str = |p: String| build::ext(env, &p).and_then(Value::as_str).unwrap_or("").to_owned();
        for (i, n) in counts.iter().enumerate() {
            let talker = ext_str(format!("/sentences/{i}/talker"));
            let seq = ext_str(format!("/sentences/{i}/seq_id"));
            let channel = ext_str(format!("/sentences/{i}/channel"));
            let f = if i + 1 == counts.len() { fill } else { 0 };
            let body = format!("{talker},{},{},{seq},{channel},{},{f}", counts.len(), i + 1, &armored[at..at + n]);
            at += n;
            out.extend_from_slice(format!("!{body}*{}", checksum(body.as_bytes())).as_bytes());
            out.extend_from_slice(ext_str(format!("/sentences/{i}/end")).as_bytes());
        }
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let parsed = parse(src)?;
        let total = parsed.sentences.len();
        let mut out = Vec::new();
        for (i, s) in parsed.sentences.iter().enumerate() {
            let p = |k: &str| format!("/sentences/{i}/{k}");
            out.push((p("talker"), s.talker.clone()));
            out.push((p("total"), total.to_string()));
            out.push((p("number"), (i + 1).to_string()));
            out.push((p("seq_id"), s.seq_id.clone()));
            out.push((p("channel"), s.channel.clone()));
            out.push((p("payload_chars"), s.payload.len().to_string()));
            out.push((p("fill"), s.fill.to_string()));
            out.push((p("checksum"), s.checksum.clone()));
            out.push((p("end"), format!("{:?}", s.end)));
        }
        out.extend(parsed.msg.iter().map(|(n, v)| (format!("/msg/{n}"), v.text())));
        out.push(("/padding".to_owned(), parsed.padding.to_string()));
        Ok(out)
    }
}
