//! ASTERIX Category 062, SDPS system track data, as EUROCONTROL-SPEC-0149-9 edition 1.21
//! defines it. The data block, record and FSPEC structure and the explicit-length RE and SP
//! fields follow ASTERIX Part 1 (EUROCONTROL-SPEC-0149, edition 3.1).
//!
//! One source unit is one data block: CAT (one octet, 62), LEN (two octets, the whole block)
//! and one or more records, each an FSPEC followed by the items it flags, in UAP order. Each
//! record becomes one envelope.
//!
//! Supported items: I062/010, 015, 040, 060, 070, 080, 100, 105, 130, 135, 136, 185, 200, 210,
//! 220, 245, and the RE and SP fields carried as opaque bytes. A record that flags any other
//! item, or a spare FRN, quarantines the whole block: without the item's layout the rest of
//! the block cannot be read. A record that frames correctly but is bad on its own (a missing
//! mandatory item, a value out of range) is quarantined alone, with its own bytes, and the
//! other records in the block go on.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::bits::{BitReader, BitWriter};
use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Cat062;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "EUROCONTROL Specification for Surveillance Data Exchange, ASTERIX Part 9, Category 062: SDPS System Track Data (EUROCONTROL-SPEC-0149-9), edition 1.21",
        url: "https://www.eurocontrol.int/publication/cat062-eurocontrol-specification-surveillance-data-exchange-asterix-part-9-category-062",
    },
    PublicSpec {
        title: "EUROCONTROL Specification for Surveillance Data Exchange, Part 1: All Purpose Structured EUROCONTROL Surveillance Information Exchange (ASTERIX) (EUROCONTROL-SPEC-0149), edition 3.1",
        url: "https://www.eurocontrol.int/publication/eurocontrol-specification-surveillance-data-exchange-part-i",
    },
];

const CAT: u64 = 62;
/// I062/105: 180 / 2^25 degrees per LSB.
const LATLON_LSB_DEG: f64 = 180.0 / 33_554_432.0;
/// 90 and 180 degrees in I062/105 LSBs.
const LAT_MAX: i64 = 1 << 24;
const LON_MAX: i64 = 1 << 25;
/// I062/130: 6.25 ft per LSB, 0.3048 m per ft.
const ALT_LSB_M: f64 = 6.25 * 0.3048;
/// I062/130 Vmin -1500 ft and Vmax 150000 ft, in LSBs.
const ALT_MIN: i64 = -240;
const ALT_MAX: i64 = 24_000;
/// I062/185: 0.25 m/s per LSB.
const VEL_LSB_MPS: f64 = 0.25;
/// I062/070: 1/128 s per LSB; one day in LSBs.
const TOD_DAY: i64 = 86_400 * 128;
/// I062/080 has a first part and six extents in edition 1.21.
const TRACK_STATUS: &[&[(&str, K)]] = &[
    &[("MON", U(1)), ("SPI", U(1)), ("MRH", U(1)), ("SRC", U(3)), ("CNF", U(1))],
    &[("SIM", U(1)), ("TSE", U(1)), ("TSB", U(1)), ("FPC", U(1)), ("AFF", U(1)), ("STP", U(1)), ("KOS", U(1))],
    &[("AMA", U(1)), ("MD4", U(2)), ("ME", U(1)), ("MI", U(1)), ("MD5", U(2))],
    &[("CST", U(1)), ("PSR", U(1)), ("SSR", U(1)), ("MDS", U(1)), ("ADS", U(1)), ("SUC", U(1)), ("AAC", U(1))],
    &[("SDS", U(2)), ("EMS", U(3)), ("PFT", U(1)), ("FPLT", U(1))],
    &[("DUPT", U(1)), ("DUPF", U(1)), ("DUPM", U(1)), ("SFC", U(1)), ("IDD", U(1)), ("IEC", U(1)), ("MLAT", U(1))],
    &[("M5I", U(1)), ("spare", Spare(6))],
];

/// One subfield of a fixed-length item.
#[derive(Debug, Clone, Copy)]
enum K {
    /// Unsigned, this many bits.
    U(usize),
    /// Two's complement, this many bits.
    I(usize),
    /// Spare bits: framing, written as zero.
    Spare(usize),
    /// A 12-bit Mode 3/A code, carried as four octal digits.
    Octal,
    /// Eight 6-bit character codes, carried as codes.
    Chars,
}
use K::{Chars, I, Octal, Spare, U};

fn kind_bits(k: K) -> usize {
    match k {
        U(n) | I(n) | Spare(n) => n,
        Octal => 12,
        Chars => 48,
    }
}

#[derive(Debug, Clone, Copy)]
enum Item {
    Fixed(&'static str, &'static [(&'static str, K)]),
    TrackStatus,
    /// RE or SP: a length octet that counts itself, then opaque octets.
    Explicit(&'static str),
    Unsupported(&'static str),
    SpareFrn,
}

/// The UAP, FRN 1 to 35 (Table 1 of the category specification).
const UAP: [Item; 35] = [
    Item::Fixed("I010", &[("SAC", U(8)), ("SIC", U(8))]),
    Item::SpareFrn,
    Item::Fixed("I015", &[("SID", U(8))]),
    Item::Fixed("I070", &[("TOD", U(24))]),
    Item::Fixed("I105", &[("LAT", I(32)), ("LON", I(32))]),
    Item::Fixed("I100", &[("X", I(24)), ("Y", I(24))]),
    Item::Fixed("I185", &[("VX", I(16)), ("VY", I(16))]),
    Item::Fixed("I210", &[("AX", I(8)), ("AY", I(8))]),
    Item::Fixed("I060", &[("V", U(1)), ("G", U(1)), ("CH", U(1)), ("spare", Spare(1)), ("MODE3A", Octal)]),
    Item::Fixed("I245", &[("STI", U(2)), ("spare", Spare(6)), ("CHARS", Chars)]),
    Item::Unsupported("I062/380 Aircraft Derived Data"),
    Item::Fixed("I040", &[("TRK", U(16))]),
    Item::TrackStatus,
    Item::Unsupported("I062/290 System Track Update Ages"),
    Item::Fixed("I200", &[("TRANS", U(2)), ("LONG", U(2)), ("VERT", U(2)), ("ADF", U(1)), ("spare", Spare(1))]),
    Item::Unsupported("I062/295 Track Data Ages"),
    Item::Fixed("I136", &[("MFL", I(16))]),
    Item::Fixed("I130", &[("ALT", I(16))]),
    Item::Fixed("I135", &[("QNH", U(1)), ("CTBA", I(15))]),
    Item::Fixed("I220", &[("ROCD", I(16))]),
    Item::Unsupported("I062/390 Flight Plan Related Data"),
    Item::Unsupported("I062/270 Target Size & Orientation"),
    Item::Unsupported("I062/300 Vehicle Fleet Identification"),
    Item::Unsupported("I062/110 Mode 5 Data reports & Extended Mode 1 Code"),
    Item::Unsupported("I062/120 Track Mode 2 Code"),
    Item::Unsupported("I062/510 Composed Track Number"),
    Item::Unsupported("I062/500 Estimated Accuracies"),
    Item::Unsupported("I062/340 Measured Information"),
    Item::SpareFrn,
    Item::SpareFrn,
    Item::SpareFrn,
    Item::SpareFrn,
    Item::SpareFrn,
    Item::Explicit("RE"),
    Item::Explicit("SP"),
];

const MANDATORY: Means = Means::Rejected;

macro_rules! rule {
    ($p:expr, $t:expr, $m:expr) => {
        FieldRule { pointer: $p, target: $t, meaning: $m, specials: &[] }
    };
    ($p:expr, $t:expr, $m:expr, [$($s:expr),* $(,)?]) => {
        FieldRule { pointer: $p, target: $t, meaning: $m, specials: &[$($s),*] }
    };
}

const PT: Target = Target::Passthrough;
const FR: Target = Target::Framing;
const NOT_SENT: &str = "The item was not sent; the extension is omitted, never defaulted";
const EXTENT_NOT_SENT: &str = "This extent of I062/080 was not sent; the extension is omitted, never defaulted to 0";

const FIELDS: &[FieldRule] = &[
    rule!(
        "/cat",
        FR,
        "Data category, one octet; 62 for system track data",
        [special("other", Means::Rejected, "Not a CAT062 data block")]
    ),
    rule!(
        "/len",
        FR,
        "Data block length in octets, two octets, counting CAT and LEN; rebuilt from the records",
        [
            special("mismatch", Means::Rejected, "LEN differs from the number of octets received"),
            special("3", Means::Rejected, "A data block with no records")
        ]
    ),
    rule!(
        "/records/*/fspec",
        FR,
        "Field specification: one bit per FRN of the UAP, seven per octet, the last bit of each octet is FX; rebuilt minimal from the items present",
        [
            special(
                "unsupported item",
                Means::Rejected,
                "FRN 11, 14, 16 or 21 to 28 (I062/380, 290, 295, 390, 270, 300, 110, 120, 510, 500, 340): this adapter does not read those items, so the block is quarantined with the item named"
            ),
            special("spare FRN", Means::Rejected, "FRN 2 or 29 to 33 are spare and never set"),
            special("past FRN 35", Means::Rejected, "An FSPEC longer than five octets"),
            special(
                "non-minimal",
                Means::Value,
                "Trailing FSPEC octets with no item bits set carry no data; the encoder writes the minimal FSPEC and the round trip names the difference"
            )
        ]
    ),
    rule!(
        "/records/*/I010/SAC",
        Target::Primitive("provenance.originator"),
        "I062/010 System Area Code; with SIC forms the originator cat062:<sac>/<sic> and the entity ID cat062:<sac>/<sic>/<track number>",
        [special("missing", MANDATORY, "I062/010 shall be present in every record")]
    ),
    rule!(
        "/records/*/I010/SIC",
        Target::Primitive("provenance.originator"),
        "I062/010 System Identification Code",
        [special("missing", MANDATORY, "I062/010 shall be present in every record")]
    ),
    rule!(
        "/records/*/I015/SID",
        PT,
        "I062/015 Service Identification, allocated by the system",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I040/TRK",
        Target::Primitive("identity.native_id"),
        "I062/040 Track Number, 16 bits, written as a decimal string",
        [special("missing", MANDATORY, "I062/040 shall be present in every record")]
    ),
    rule!(
        "/records/*/I060/V",
        PT,
        "I062/060 V: 0 code validated, 1 code not validated",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I060/G", PT, "I062/060 G: 0 default, 1 garbled code"),
    rule!("/records/*/I060/CH", PT, "I062/060 CH: 0 no change, 1 Mode 3/A has changed"),
    rule!(
        "/records/*/I060/spare",
        FR,
        "I062/060 bit 13, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!("/records/*/I060/MODE3A", PT, "I062/060 Mode 3/A code, carried as four octal digits"),
    rule!(
        "/records/*/I070/TOD",
        PT,
        "I062/070 Time of Track Information: time of the track state vector since the last UTC midnight, 1/128 s. A time of day only, no date, so time.observed_at is unknown: a date is never inferred",
        [
            special("missing", MANDATORY, "I062/070 shall be present in every record"),
            special(
                "11059200 or more",
                Means::Rejected,
                "24 h or more is not a time of day (the specification does not address leap seconds)"
            )
        ]
    ),
    rule!(
        "/records/*/I080/MON",
        PT,
        "I062/080 first part MON: 0 multisensor, 1 monosensor track",
        [special("missing", MANDATORY, "I062/080 shall be present in every record")]
    ),
    rule!("/records/*/I080/SPI", PT, "I062/080 SPI: 1 SPI present in the last report"),
    rule!("/records/*/I080/MRH", PT, "I062/080 MRH: most reliable height, 0 barometric, 1 geometric"),
    rule!(
        "/records/*/I080/SRC",
        PT,
        "I062/080 SRC: source of the calculated altitude in I062/130, 0 to 7 (0 no source)"
    ),
    rule!("/records/*/I080/CNF", PT, "I062/080 CNF: 0 confirmed, 1 tentative track"),
    rule!(
        "/records/*/I080/SIM",
        PT,
        "I062/080 first extent SIM: 0 actual, 1 simulated track",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!("/records/*/I080/TSE", PT, "I062/080 TSE: 1 last message for the track"),
    rule!("/records/*/I080/TSB", PT, "I062/080 TSB: 1 first message for the track"),
    rule!("/records/*/I080/FPC", PT, "I062/080 FPC: 1 flight plan correlated"),
    rule!("/records/*/I080/AFF", PT, "I062/080 AFF: 1 ADS-B data inconsistent with other surveillance"),
    rule!("/records/*/I080/STP", PT, "I062/080 STP: 1 slave track promotion"),
    rule!("/records/*/I080/KOS", PT, "I062/080 KOS: 0 complementary, 1 background service used"),
    rule!(
        "/records/*/I080/AMA",
        PT,
        "I062/080 second extent AMA: 1 track from amalgamation",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!("/records/*/I080/MD4", PT, "I062/080 MD4: Mode 4, 0 none, 1 friendly, 2 unknown, 3 no reply"),
    rule!("/records/*/I080/ME", PT, "I062/080 ME: 1 military emergency"),
    rule!("/records/*/I080/MI", PT, "I062/080 MI: 1 military identification"),
    rule!("/records/*/I080/MD5", PT, "I062/080 MD5: Mode 5, 0 none, 1 friendly, 2 unknown, 3 no reply"),
    rule!(
        "/records/*/I080/CST",
        PT,
        "I062/080 third extent CST: 1 coasting",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!("/records/*/I080/PSR", PT, "I062/080 PSR: 1 PSR update age above threshold"),
    rule!("/records/*/I080/SSR", PT, "I062/080 SSR: 1 SSR update age above threshold"),
    rule!("/records/*/I080/MDS", PT, "I062/080 MDS: 1 Mode S update age above threshold"),
    rule!("/records/*/I080/ADS", PT, "I062/080 ADS: 1 ADS-B update age above threshold"),
    rule!("/records/*/I080/SUC", PT, "I062/080 SUC: 1 special used code"),
    rule!("/records/*/I080/AAC", PT, "I062/080 AAC: 1 assigned Mode A code conflict"),
    rule!(
        "/records/*/I080/SDS",
        PT,
        "I062/080 fourth extent SDS: 0 combined, 1 co-operative only, 2 non-co-operative only",
        [
            special("missing", Means::Absent, EXTENT_NOT_SENT),
            special("3", Means::Value, "Not defined by the specification; carried as sent")
        ]
    ),
    rule!(
        "/records/*/I080/EMS",
        PT,
        "I062/080 EMS: emergency status 0 to 6",
        [special("7", Means::Value, "Undefined; carried as sent")]
    ),
    rule!("/records/*/I080/PFT", PT, "I062/080 PFT: 1 potential false track"),
    rule!("/records/*/I080/FPLT", PT, "I062/080 FPLT: 1 track created or updated with flight plan data"),
    rule!(
        "/records/*/I080/DUPT",
        PT,
        "I062/080 fifth extent DUPT: 1 duplicate Mode 3/A code",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!("/records/*/I080/DUPF", PT, "I062/080 DUPF: 1 duplicate flight plan"),
    rule!("/records/*/I080/DUPM", PT, "I062/080 DUPM: 1 duplicate flight plan due to manual correlation"),
    rule!("/records/*/I080/SFC", PT, "I062/080 SFC: 1 surface target (implementation dependent)"),
    rule!("/records/*/I080/IDD", PT, "I062/080 IDD: 1 duplicate flight ID"),
    rule!("/records/*/I080/IEC", PT, "I062/080 IEC: 1 inconsistent emergency code"),
    rule!("/records/*/I080/MLAT", PT, "I062/080 MLAT: 1 MLAT update age above threshold"),
    rule!(
        "/records/*/I080/M5I",
        PT,
        "I062/080 sixth extent M5I: 1 Mode 5 update age above threshold",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!(
        "/records/*/I080/spare",
        FR,
        "I062/080 sixth extent bits 7 to 2, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I080/FX/*",
        FR,
        "I062/080 FX bit of the first part and of each extent; rebuilt from the extents present",
        [special(
            "set on the sixth extent",
            Means::Rejected,
            "Edition 1.21 defines six extents; a seventh cannot be read"
        )]
    ),
    rule!(
        "/records/*/I100/X",
        PT,
        "I062/100 Calculated Track Position (Cartesian) X, 0.5 m, in the system's own plane projection; not mapped, the projection is system specific",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I100/Y", PT, "I062/100 Calculated Track Position (Cartesian) Y, 0.5 m"),
    rule!(
        "/records/*/I105/LAT",
        Target::Primitive("space.position"),
        "I062/105 latitude, WGS-84, 180/2^25 degree, two's complement",
        [
            special("missing", Means::Absent, "I062/105 not sent: space.position is omitted"),
            special("other", Means::Rejected, "Beyond +-90 degrees")
        ]
    ),
    rule!(
        "/records/*/I105/LON",
        Target::Primitive("space.position"),
        "I062/105 longitude, WGS-84, 180/2^25 degree, two's complement",
        [special("other", Means::Rejected, "Outside -180 to 180 degrees (180 itself is excluded)")]
    ),
    rule!(
        "/records/*/I130/ALT",
        Target::Primitive("space.altitude"),
        "I062/130 Calculated Track Geometric Altitude, 6.25 ft, converted to m. The specification defines it as the vertical distance to the projection of the position on the WGS-84 ellipsoid, so the reference is HAE",
        [
            special("missing", Means::Absent, "I062/130 not sent: space.altitude is omitted"),
            special("other", Means::Rejected, "Below Vmin -1500 ft or above Vmax 150000 ft")
        ]
    ),
    rule!(
        "/records/*/I135/QNH",
        PT,
        "I062/135 QNH: 0 no QNH correction, 1 QNH correction applied",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I135/CTBA",
        PT,
        "I062/135 Calculated Track Barometric Altitude, 1/4 FL, two's complement; barometric, so not mapped to space.altitude"
    ),
    rule!(
        "/records/*/I136/MFL",
        PT,
        "I062/136 Measured Flight Level, 1/4 FL, two's complement; barometric, so not mapped to space.altitude",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I185/VX",
        PT,
        "I062/185 Vx, 0.25 m/s, two's complement, x towards east. The source of truth for space.speed and space.course, which are derived from it and Vy",
        [special("missing", Means::Absent, "I062/185 not sent: space.speed and space.course are omitted")]
    ),
    rule!(
        "/records/*/I185/VY",
        PT,
        "I062/185 Vy, 0.25 m/s, two's complement, y towards geographical north at the target"
    ),
    rule!(
        "/records/*/I185/derived_speed",
        Target::Primitive("space.speed"),
        "Not a source field: speed derived from I062/185 as 0.25 * sqrt(Vx^2 + Vy^2) m/s. Not exactly invertible: the encoder keeps the source's Vx and Vy when speed and course agree with them, and otherwise rebuilds each from speed and course to the nearest 0.25 m/s",
        [special("missing", Means::Absent, "I062/185 not sent")]
    ),
    rule!(
        "/records/*/I185/derived_course",
        Target::Primitive("space.course"),
        "Not a source field: course over ground derived from I062/185 as the bearing of (Vx east, Vy north), degrees from true north. Not exactly invertible, so the encoder rebuilds I062/185 from Vx and Vy and checks that the course agrees",
        [
            special("missing", Means::Absent, "I062/185 not sent"),
            special("0,0", Means::Absent, "Vx and Vy both zero: no direction of motion, so course is omitted")
        ]
    ),
    rule!(
        "/records/*/I200/TRANS",
        PT,
        "I062/200 TRANS: 0 constant course, 1 right turn, 2 left turn, 3 undetermined",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I200/LONG",
        PT,
        "I062/200 LONG: 0 constant groundspeed, 1 increasing, 2 decreasing, 3 undetermined"
    ),
    rule!("/records/*/I200/VERT", PT, "I062/200 VERT: 0 level, 1 climb, 2 descent, 3 undetermined"),
    rule!("/records/*/I200/ADF", PT, "I062/200 ADF: 1 altitude discrepancy"),
    rule!(
        "/records/*/I200/spare",
        FR,
        "I062/200 bit 1, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I210/AX",
        PT,
        "I062/210 Ax, 0.25 m/s^2, two's complement",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("127", Means::Value, "Maximum value means maximum value or above: a bound, carried as sent")
        ]
    ),
    rule!(
        "/records/*/I210/AY",
        PT,
        "I062/210 Ay, 0.25 m/s^2, two's complement",
        [special("127", Means::Value, "Maximum value means maximum value or above: a bound, carried as sent")]
    ),
    rule!(
        "/records/*/I220/ROCD",
        PT,
        "I062/220 Calculated Rate of Climb/Descent, 6.25 ft/min, two's complement, positive is climb",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I245/STI",
        PT,
        "I062/245 STI: 0 callsign or registration downlinked, 1 callsign not downlinked, 2 registration not downlinked",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("3", Means::Value, "Invalid; carried as sent with the characters")
        ]
    ),
    rule!(
        "/records/*/I245/spare",
        FR,
        "I062/245 bits 54 to 49, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I245/CHARS",
        PT,
        "I062/245 target identification, eight 6-bit character codes carried as codes: the character table is in ICAO Annex 10, which is not a public document, so the codes are not turned into text"
    ),
    rule!(
        "/records/*/RE/len",
        FR,
        "Reserved Expansion Field length octet, counting itself; rebuilt",
        [special("0", Means::Rejected, "A length must count its own octet")]
    ),
    rule!(
        "/records/*/RE/data",
        PT,
        "Reserved Expansion Field contents after the length octet, carried as lowercase hex; not interpreted",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("empty", Means::Value, "Length 1: carried as an empty string")
        ]
    ),
    rule!(
        "/records/*/SP/len",
        FR,
        "Special Purpose Field length octet, counting itself; rebuilt",
        [special("0", Means::Rejected, "A length must count its own octet")]
    ),
    rule!(
        "/records/*/SP/data",
        PT,
        "Special Purpose Field contents after the length octet, carried as lowercase hex; not interpreted",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("empty", Means::Value, "Length 1: carried as an empty string")
        ]
    ),
];

/// A decoded subfield value.
#[derive(Debug, Clone, PartialEq)]
enum Raw {
    Int(i64),
    /// Octal digits or hex octets.
    Text(String),
    Codes(Vec<u8>),
}

impl Raw {
    fn json(&self) -> Value {
        match self {
            Raw::Int(n) => Value::from(*n),
            Raw::Text(s) => Value::from(s.clone()),
            Raw::Codes(c) => Value::from(c.clone()),
        }
    }
    fn text(&self) -> String {
        match self {
            Raw::Int(n) => n.to_string(),
            Raw::Text(s) => s.clone(),
            Raw::Codes(c) => c.iter().map(u8::to_string).collect::<Vec<_>>().join(" "),
        }
    }
}

/// One record: its octets, its FSPEC and its fields as (pointer under the record, value).
struct Rec {
    bytes: Vec<u8>,
    fspec: Vec<u8>,
    fields: Vec<(String, Raw)>,
}

impl Rec {
    fn int(&self, name: &str) -> Option<i64> {
        self.fields.iter().find(|(n, _)| n == name).and_then(|(_, v)| if let Raw::Int(i) = v { Some(*i) } else { None })
    }
}

struct Block {
    len: usize,
    records: Vec<Rec>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Read one fixed-length item.
fn read_fixed(name: &str, subs: &[(&'static str, K)], data: &[u8], p: &str) -> Result<Vec<(String, Raw)>, Reason> {
    let bits: usize = subs.iter().map(|(_, k)| kind_bits(*k)).sum();
    let short = || reason(ReasonCode::BadFormat, &format!("{p}/{name}"), "record ends inside the item");
    let octets = data.get(..bits / 8).ok_or_else(short)?;
    let mut r = BitReader::new(octets, bits);
    let mut out = Vec::with_capacity(subs.len());
    for (sub, k) in subs {
        let v = match k {
            U(n) | Spare(n) => r.u(*n).map(|v| Raw::Int(v as i64)),
            I(n) => r.i(*n).map(Raw::Int),
            Octal => r.u(12).map(|v| Raw::Text(format!("{v:04o}"))),
            Chars => (0..8).map(|_| r.u(6).map(|c| c as u8)).collect::<Option<Vec<u8>>>().map(Raw::Codes),
        };
        out.push((format!("{name}/{sub}"), v.ok_or_else(short)?));
    }
    Ok(out)
}

fn parse_record(data: &[u8], p: &str) -> Result<(Rec, usize), Reason> {
    let mut at = 0;
    let mut fspec = Vec::new();
    loop {
        let b = *data.get(at).ok_or_else(|| reason(ReasonCode::BadFormat, &format!("{p}/fspec"), "truncated FSPEC"))?;
        fspec.push(b);
        at += 1;
        if b & 1 == 0 {
            break;
        }
        if fspec.len() == 5 {
            return Err(reason(ReasonCode::NotAllowedValue, &format!("{p}/fspec"), "FSPEC extends past FRN 35"));
        }
    }
    let mut fields = Vec::new();
    for (i, item) in UAP.iter().enumerate() {
        let (octet, bit) = (i / 7, 7 - i % 7);
        if fspec.get(octet).is_none_or(|b| b >> bit & 1 == 0) {
            continue;
        }
        let frn = i + 1;
        match *item {
            Item::Fixed(name, subs) => {
                let got = read_fixed(name, subs, &data[at..], p)?;
                at += subs.iter().map(|(_, k)| kind_bits(*k)).sum::<usize>() / 8;
                fields.extend(got);
            }
            Item::TrackStatus => {
                for (e, subs) in TRACK_STATUS.iter().enumerate() {
                    let b = *data.get(at).ok_or_else(|| {
                        reason(ReasonCode::BadFormat, &format!("{p}/I080"), "record ends inside I062/080")
                    })?;
                    at += 1;
                    let mut r = BitReader::new(std::slice::from_ref(&b), 8);
                    for (sub, k) in *subs {
                        let v = r.u(kind_bits(*k)).unwrap_or(0) as i64;
                        fields.push((format!("I080/{sub}"), Raw::Int(v)));
                    }
                    let fx = i64::from(b & 1);
                    fields.push((format!("I080/FX/{e}"), Raw::Int(fx)));
                    if fx == 0 {
                        break;
                    }
                    if e + 1 == TRACK_STATUS.len() {
                        return Err(reason(
                            ReasonCode::NotAllowedValue,
                            &format!("{p}/I080/FX/{e}"),
                            "I062/080 extends past its sixth extent, which edition 1.21 does not define",
                        ));
                    }
                }
            }
            Item::Explicit(name) => {
                let len = usize::from(*data.get(at).ok_or_else(|| {
                    reason(ReasonCode::BadFormat, &format!("{p}/{name}/len"), "record ends before the length octet")
                })?);
                if len == 0 {
                    return Err(reason(
                        ReasonCode::BadFormat,
                        &format!("{p}/{name}/len"),
                        "length 0: the length counts its own octet",
                    ));
                }
                let body = data.get(at + 1..at + len).ok_or_else(|| {
                    reason(ReasonCode::BadFormat, &format!("{p}/{name}/len"), "length runs past the data block")
                })?;
                fields.push((format!("{name}/len"), Raw::Int(len as i64)));
                fields.push((format!("{name}/data"), Raw::Text(hex(body))));
                at += len;
            }
            Item::Unsupported(title) => {
                return Err(reason(
                    ReasonCode::NotAllowedValue,
                    &format!("{p}/fspec"),
                    format!("FRN {frn} ({title}) is not supported by this adapter"),
                ));
            }
            Item::SpareFrn => {
                return Err(reason(
                    ReasonCode::NotAllowedValue,
                    &format!("{p}/fspec"),
                    format!("FRN {frn} is spare and must not be set"),
                ));
            }
        }
    }
    Ok((Rec { bytes: data[..at].to_vec(), fspec, fields }, at))
}

fn parse(src: &[u8]) -> Result<Block, Vec<Reason>> {
    let one = |code, path: &str, d: String| Err(vec![reason(code, path, d)]);
    if src.len() < 3 {
        return one(ReasonCode::BadFormat, "", format!("a data block has at least 3 octets, found {}", src.len()));
    }
    if u64::from(src[0]) != CAT {
        return one(ReasonCode::NotAllowedValue, "/cat", format!("category {} is not 62", src[0]));
    }
    let len = usize::from(src[1]) << 8 | usize::from(src[2]);
    if len != src.len() {
        return one(ReasonCode::BadFormat, "/len", format!("LEN says {len} octets, the data block has {}", src.len()));
    }
    if len == 3 {
        return one(ReasonCode::BadFormat, "/len", "a data block carries at least one record".into());
    }
    let mut records = Vec::new();
    let mut at = 3;
    while at < len {
        let (rec, used) = parse_record(&src[at..], &format!("/records/{}", records.len())).map_err(|r| vec![r])?;
        records.push(rec);
        at += used;
    }
    Ok(Block { len, records })
}

/// Arctangent from IEEE basic operations and square root only, so every platform gives the
/// same bits (a libm `atan2` may differ in the last place between platforms).
fn atan(t: f64) -> f64 {
    let (neg, t) = if t < 0.0 { (true, -t) } else { (false, t) };
    let (inv, mut t) = if t > 1.0 { (true, 1.0 / t) } else { (false, t) };
    // atan(t) = 2 atan(t / (1 + sqrt(1 + t^2))), twice: |t| <= tan(pi/16) < 0.2.
    for _ in 0..2 {
        t /= 1.0 + (1.0 + t * t).sqrt();
    }
    let t2 = t * t;
    let (mut term, mut sum) = (t, 0.0);
    for n in 0..16 {
        let k = f64::from(2 * n + 1);
        sum += if n % 2 == 0 { term / k } else { -term / k };
        term *= t2;
    }
    let mut r = 4.0 * sum;
    if inv {
        r = std::f64::consts::FRAC_PI_2 - r;
    }
    if neg { -r } else { r }
}

/// Sine and cosine of `deg` degrees from IEEE basic operations only, for the reason given at
/// [`atan`].
fn sin_cos(deg: f64) -> (f64, f64) {
    let d = deg.rem_euclid(360.0);
    let quadrant = (d / 90.0).floor();
    let x = (d - 90.0 * quadrant) * (std::f64::consts::PI / 180.0);
    // Taylor series on [0, pi/2]; the 13th terms are far below the last place.
    let (mut sin, mut cos, mut ts, mut tc) = (0.0, 0.0, x, 1.0);
    for n in 0..13 {
        sin += ts;
        cos += tc;
        let k = f64::from(2 * n + 1);
        ts *= -x * x / ((k + 1.0) * (k + 2.0));
        tc *= -x * x / (k * (k + 1.0));
    }
    match quadrant as u8 {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

/// Speed (m/s) and, when moving, course (degrees from true north) for raw Vx (east) and Vy
/// (north).
fn speed_course(vx: i64, vy: i64) -> (f64, Option<f64>) {
    let speed = ((vx * vx + vy * vy) as f64).sqrt() * VEL_LSB_MPS;
    if vx == 0 && vy == 0 {
        return (speed, None);
    }
    let deg = 180.0 / std::f64::consts::PI;
    let (e, n) = (vx as f64, vy as f64);
    let c = match vy {
        0 if vx > 0 => 90.0,
        0 => 270.0,
        _ if vy > 0 => atan(e / n) * deg,
        _ => atan(e / n) * deg + 180.0,
    };
    let c = if c < 0.0 { c + 360.0 } else { c };
    (speed, Some(if c >= 360.0 { 0.0 } else { c }))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(1.0)
}

impl Adapter for Cat062 {
    fn id(&self) -> &'static str {
        "cat062"
    }
    fn content_type(&self) -> &'static str {
        "application/octet-stream"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/cat062.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let block = parse(src)?;
        let mut out = Vec::with_capacity(block.records.len());
        for (i, rec) in block.records.iter().enumerate() {
            // A record that frames correctly but is bad on its own is quarantined alone.
            let mut reasons = Vec::new();
            let p = format!("/records/{i}");
            for (item, sub) in [("I010", "SAC"), ("I040", "TRK"), ("I070", "TOD"), ("I080", "MON")] {
                if rec.int(&format!("{item}/{sub}")).is_none() {
                    reasons.push(reason(
                        ReasonCode::MissingRequired,
                        &format!("{p}/{item}"),
                        format!("I062/{} shall be present in every record", &item[1..]),
                    ));
                }
            }
            if let Some(tod) = rec.int("I070/TOD")
                && tod >= TOD_DAY
            {
                reasons.push(reason(
                    ReasonCode::OutOfRange,
                    &format!("{p}/I070/TOD"),
                    format!("{tod} is 24 h or more after midnight"),
                ));
            }
            let mapped = ["I010/SAC", "I010/SIC", "I040/TRK", "I105/LAT", "I105/LON", "I130/ALT"];
            let mut ext = BTreeMap::new();
            for (name, v) in &rec.fields {
                let framing = name.ends_with("/spare") || name.ends_with("/len") || name.starts_with("I080/FX/");
                if !mapped.contains(&name.as_str()) && !framing {
                    ext.insert(format!("{p}/{name}"), v.json());
                }
            }
            let position = match (rec.int("I105/LAT"), rec.int("I105/LON")) {
                (Some(lat), Some(lon)) => {
                    if lat.abs() > LAT_MAX {
                        reasons.push(reason(
                            ReasonCode::OutOfRange,
                            &format!("{p}/I105/LAT"),
                            format!("{lat} is beyond 90 degrees"),
                        ));
                    }
                    if !(-LON_MAX..LON_MAX).contains(&lon) {
                        reasons.push(reason(
                            ReasonCode::OutOfRange,
                            &format!("{p}/I105/LON"),
                            format!("{lon} is outside -180 to 180 degrees"),
                        ));
                    }
                    Tri::Present(Position {
                        lat_deg: lat as f64 * LATLON_LSB_DEG,
                        lon_deg: lon as f64 * LATLON_LSB_DEG,
                    })
                }
                _ => Tri::Absent,
            };
            let altitude = match rec.int("I130/ALT") {
                Some(alt) => {
                    if !(ALT_MIN..=ALT_MAX).contains(&alt) {
                        reasons.push(reason(
                            ReasonCode::OutOfRange,
                            &format!("{p}/I130/ALT"),
                            format!("{alt} is outside -1500 ft to 150000 ft"),
                        ));
                    }
                    Tri::Present(Altitude { value_m: alt as f64 * ALT_LSB_M, reference: Tri::Present("HAE".into()) })
                }
                None => Tri::Absent,
            };
            let (speed_mps, course) = match (rec.int("I185/VX"), rec.int("I185/VY")) {
                (Some(vx), Some(vy)) => {
                    let (s, c) = speed_course(vx, vy);
                    let course = match c {
                        Some(c) => Tri::Present(Course { value_deg: c, reference: Tri::Present("true".into()) }),
                        None => Tri::Absent,
                    };
                    (Tri::Present(s), course)
                }
                _ => (Tri::Absent, Tri::Absent),
            };
            let any = [position.is_absent(), altitude.is_absent(), speed_mps.is_absent()].contains(&false);
            let space = if any {
                Tri::Present(Space { datum: Tri::Present("WGS84".into()), position, altitude, course, speed_mps })
            } else {
                Tri::Absent
            };
            let (sac, sic, trk) =
                (rec.int("I010/SAC").unwrap_or(0), rec.int("I010/SIC").unwrap_or(0), rec.int("I040/TRK").unwrap_or(0));
            let r = Record {
                entity_id: format!("cat062:{sac}/{sic}/{trk}"),
                kind: "track",
                native_id: trk.to_string(),
                observed_at: Tri::Unknown,
                source_clock: Tri::Absent,
                valid_until: Tri::Absent,
                space,
                uncertainty: Tri::Absent,
                originator: Tri::Present(format!("cat062:{sac}/{sic}")),
                extensions: ext,
            };
            out.push(if reasons.is_empty() {
                Decoded::Envelope(build::envelope(self, ctx, &rec.bytes, i, r))
            } else {
                Decoded::Quarantined { raw: rec.bytes.clone(), reasons }
            });
        }
        Ok(out)
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        if envelopes.is_empty() {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a data block carries at least one record")]);
        }
        let mut body = Vec::new();
        for (k, env) in envelopes.iter().enumerate() {
            body.extend(encode_record(env, k).map_err(|r| vec![r])?);
        }
        let len = body.len() + 3;
        if len > usize::from(u16::MAX) {
            return Err(vec![reason(ReasonCode::OutOfRange, "/len", "the records exceed 65535 octets")]);
        }
        let mut out = vec![CAT as u8, (len >> 8) as u8, len as u8];
        out.extend(body);
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let block = parse(src)?;
        let mut out = vec![("/cat".to_owned(), CAT.to_string()), ("/len".to_owned(), block.len.to_string())];
        for (i, rec) in block.records.iter().enumerate() {
            out.push((format!("/records/{i}/fspec"), hex(&rec.fspec)));
            out.extend(rec.fields.iter().map(|(n, v)| (format!("/records/{i}/{n}"), v.text())));
        }
        Ok(out)
    }
}

fn encode_record(env: &Envelope, k: usize) -> Result<Vec<u8>, Reason> {
    let p = format!("/records/{k}");
    let ext = |name: &str| build::ext(env, &format!("{p}/{name}"));
    let missing = |name: &str| reason(ReasonCode::MissingRequired, &format!("{p}/{name}"), "needed to rebuild");
    let ext_int = |name: &str| ext(name).and_then(Value::as_i64).ok_or_else(|| missing(name));
    let space = match &env.space {
        Tri::Present(s) => Some(s),
        _ => None,
    };

    let originator = match &env.provenance.originator {
        Tri::Present(o) => o.as_str(),
        _ => "",
    };
    let (sac, sic) = originator
        .strip_prefix("cat062:")
        .and_then(|s| s.split_once('/'))
        .and_then(|(a, b)| Some((a.parse::<i64>().ok()?, b.parse::<i64>().ok()?)))
        .ok_or_else(|| reason(ReasonCode::BadFormat, "/provenance/originator", "expected cat062:<sac>/<sic>"))?;
    let trk: i64 =
        env.identity.crosswalk.first().and_then(|c| c.native_id.parse().ok()).ok_or_else(|| {
            reason(ReasonCode::BadFormat, "/identity/crosswalk/0/native_id", "track number is decimal")
        })?;
    let position = match space.map(|s| &s.position) {
        Some(Tri::Present(pos)) => Some(pos),
        Some(Tri::Unknown) => {
            return Err(reason(ReasonCode::NotAllowedValue, "/space/position", "I062/105 has no unknown value"));
        }
        _ => None,
    };
    let altitude = match space.map(|s| &s.altitude) {
        Some(Tri::Present(a)) if a.reference == Tri::Present("HAE".into()) => Some(a.value_m),
        Some(Tri::Absent) | None => None,
        Some(_) => {
            return Err(reason(
                ReasonCode::NotAllowedValue,
                "/space/altitude",
                "I062/130 is a known height above WGS-84",
            ));
        }
    };

    let speed = match space.map(|s| &s.speed_mps) {
        Some(Tri::Present(s)) => Some(*s),
        _ => None,
    };
    let course = match space.map(|s| &s.course) {
        Some(Tri::Present(c)) if c.reference == Tri::Present("true".into()) => Some(c.value_deg),
        Some(Tri::Absent) | None => None,
        Some(_) => return Err(reason(ReasonCode::NotAllowedValue, "/space/course", "I062/185 gives a true course")),
    };
    // I062/185 holds Vx and Vy, 0.25 m/s each. The source's own are kept when speed and course
    // agree with them; otherwise each is rebuilt from speed and course to the nearest step.
    let source = match (ext("I185/VX"), ext("I185/VY")) {
        (None, None) => None,
        _ => Some((ext_int("I185/VX")?, ext_int("I185/VY")?)),
    };
    let agrees = |(vx, vy): (i64, i64)| {
        let (s, c) = speed_course(vx, vy);
        let same = |a: Option<f64>, b: Option<f64>| a.zip(b).map_or(a == b, |(a, b)| close(a, b));
        same(Some(s), speed) && same(c, course)
    };
    let velocity = match (speed, course) {
        (None, None) => None,
        _ if source.is_some_and(agrees) => source,
        (Some(s), Some(c)) => {
            let (sin, cos) = sin_cos(c);
            Some(((s * sin / VEL_LSB_MPS).round() as i64, (s * cos / VEL_LSB_MPS).round() as i64))
        }
        (Some(0.0), None) => Some((0, 0)),
        _ => {
            return Err(reason(
                ReasonCode::MissingRequired,
                "/space",
                "I062/185 Vx and Vy need both speed and a true course, or a speed of 0",
            ));
        }
    };

    let mut present: Vec<usize> = Vec::new();
    let mut items: Vec<u8> = Vec::new();
    for (i, item) in UAP.iter().enumerate() {
        let bytes: Option<Vec<u8>> = match *item {
            Item::Fixed(name, subs) => {
                let is_present = match name {
                    "I010" | "I040" => true,
                    "I105" => position.is_some(),
                    "I130" => altitude.is_some(),
                    "I185" => velocity.is_some(),
                    _ => subs.iter().any(|(sub, k)| !matches!(k, Spare(_)) && ext(&format!("{name}/{sub}")).is_some()),
                };
                if !is_present {
                    None
                } else {
                    let mut w = BitWriter::new();
                    for (sub, kind) in subs {
                        let field = format!("{name}/{sub}");
                        let v = match field.as_str() {
                            "I010/SAC" => Raw::Int(sac),
                            "I010/SIC" => Raw::Int(sic),
                            "I040/TRK" => Raw::Int(trk),
                            "I105/LAT" => {
                                Raw::Int((position.map_or(0.0, |q| q.lat_deg) / LATLON_LSB_DEG).round() as i64)
                            }
                            "I105/LON" => {
                                Raw::Int((position.map_or(0.0, |q| q.lon_deg) / LATLON_LSB_DEG).round() as i64)
                            }
                            "I130/ALT" => Raw::Int((altitude.unwrap_or(0.0) / ALT_LSB_M).round() as i64),
                            "I185/VX" => Raw::Int(velocity.map_or(0, |v| v.0)),
                            "I185/VY" => Raw::Int(velocity.map_or(0, |v| v.1)),
                            _ => match kind {
                                Spare(_) => Raw::Int(0),
                                Octal => Raw::Text(
                                    ext(&field).and_then(Value::as_str).ok_or_else(|| missing(&field))?.to_owned(),
                                ),
                                Chars => Raw::Codes(
                                    ext(&field)
                                        .and_then(Value::as_array)
                                        .and_then(|a| a.iter().map(|c| c.as_u64().map(|c| c as u8)).collect())
                                        .ok_or_else(|| missing(&field))?,
                                ),
                                _ => Raw::Int(ext_int(&field)?),
                            },
                        };
                        write(&mut w, *kind, &v).ok_or_else(|| {
                            reason(ReasonCode::OutOfRange, &format!("{p}/{field}"), "does not fit the item")
                        })?;
                    }
                    Some(w.into_bytes())
                }
            }
            Item::TrackStatus => {
                let first = |e: usize| format!("I080/{}", TRACK_STATUS[e][0].0);
                let sent = (0..TRACK_STATUS.len()).take_while(|e| ext(&first(*e)).is_some()).count();
                if sent == 0 {
                    None
                } else {
                    let mut out = Vec::with_capacity(sent);
                    for (e, subs) in TRACK_STATUS.iter().take(sent).enumerate() {
                        let mut w = BitWriter::new();
                        for (sub, kind) in *subs {
                            let field = format!("I080/{sub}");
                            let v = if matches!(kind, Spare(_)) { 0 } else { ext_int(&field)? };
                            write(&mut w, *kind, &Raw::Int(v)).ok_or_else(|| {
                                reason(ReasonCode::OutOfRange, &format!("{p}/{field}"), "does not fit the item")
                            })?;
                        }
                        w.u(u64::from(e + 1 < sent), 1);
                        out.extend(w.into_bytes());
                    }
                    Some(out)
                }
            }
            Item::Explicit(name) => match ext(&format!("{name}/data")) {
                None => None,
                Some(v) => {
                    let field = format!("{name}/data");
                    let data = v.as_str().and_then(unhex).ok_or_else(|| {
                        reason(ReasonCode::BadFormat, &format!("{p}/{field}"), "lowercase hex octets")
                    })?;
                    let len = u8::try_from(data.len() + 1)
                        .map_err(|_| reason(ReasonCode::OutOfRange, &format!("{p}/{field}"), "more than 254 octets"))?;
                    let mut out = vec![len];
                    out.extend(data);
                    Some(out)
                }
            },
            Item::Unsupported(_) | Item::SpareFrn => None,
        };
        if let Some(b) = bytes {
            present.push(i);
            items.extend(b);
        }
    }
    let octets = present.last().map_or(1, |last| last / 7 + 1);
    let mut fspec = vec![0u8; octets];
    for i in present {
        fspec[i / 7] |= 1 << (7 - i % 7);
    }
    for b in fspec.iter_mut().take(octets - 1) {
        *b |= 1;
    }
    fspec.extend(items);
    Ok(fspec)
}

/// Write one subfield; `None` when the value does not fit.
fn write(w: &mut BitWriter, kind: K, v: &Raw) -> Option<()> {
    match (kind, v) {
        (U(n) | Spare(n), Raw::Int(i)) if *i >= 0 && (*i as u64) >> n == 0 => w.u(*i as u64, n),
        (I(n), Raw::Int(i)) if (-(1i64 << (n - 1))..(1i64 << (n - 1))).contains(i) => w.i(*i, n),
        (Octal, Raw::Text(s)) if s.len() == 4 && s.bytes().all(|c| (b'0'..=b'7').contains(&c)) => {
            w.u(u64::from_str_radix(s, 8).ok()?, 12)
        }
        (Chars, Raw::Codes(c)) if c.len() == 8 && c.iter().all(|c| *c < 64) => {
            for c in c {
                w.u(u64::from(*c), 6);
            }
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn course_at_the_cardinal_points_is_exact() {
        assert_eq!(speed_course(0, 4), (1.0, Some(0.0)));
        assert_eq!(speed_course(4, 0), (1.0, Some(90.0)));
        assert_eq!(speed_course(0, -4), (1.0, Some(180.0)));
        assert_eq!(speed_course(-4, 0), (1.0, Some(270.0)));
        assert_eq!(speed_course(0, 0), (0.0, None));
    }

    #[test]
    fn atan_matches_the_platform_closely() {
        for t in [-1e6, -3.0, -1.0, -0.3, -1e-9, 0.0, 1e-9, 0.2, 0.5, 1.0, 2.0, 7.5, 1e6] {
            assert!((atan(t) - f64::atan(t)).abs() < 1e-14, "{t}");
        }
        let (_, c) = speed_course(3, 4);
        assert!((c.unwrap() - 36.869_897_645_844_02).abs() < 1e-12);
    }

    #[test]
    fn every_uap_position_is_accounted_for() {
        let supported: Vec<_> = UAP
            .iter()
            .filter_map(|i| match i {
                Item::Fixed(n, _) | Item::Explicit(n) => Some(*n),
                Item::TrackStatus => Some("I080"),
                _ => None,
            })
            .collect();
        assert_eq!(supported.len(), 18);
        for n in supported {
            assert!(FIELDS.iter().any(|r| r.pointer.starts_with(&format!("/records/*/{n}/"))), "{n} has no rule");
        }
    }

    #[test]
    fn fixed_items_are_whole_octets() {
        for item in UAP {
            if let Item::Fixed(n, subs) = item {
                assert_eq!(subs.iter().map(|(_, k)| kind_bits(*k)).sum::<usize>() % 8, 0, "{n}");
            }
        }
        for subs in TRACK_STATUS {
            assert_eq!(subs.iter().map(|(_, k)| kind_bits(*k)).sum::<usize>(), 7);
        }
    }

    #[test]
    fn hex_round_trips_and_rejects_upper_case() {
        assert_eq!(unhex(&hex(&[0, 0xab, 0xff])), Some(vec![0, 0xab, 0xff]));
        assert_eq!(unhex("AB"), None);
        assert_eq!(unhex("abc"), None);
    }
}
