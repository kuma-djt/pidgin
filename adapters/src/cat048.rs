//! ASTERIX Category 048, monoradar target reports, as EUROCONTROL-SPEC-0149-4 edition 1.32
//! defines it: what one radar saw, as plots or as its own tracks. The data block, record and
//! FSPEC structure and the RE and SP fields follow ASTERIX Part 1.
//!
//! One source unit is one data block; each record becomes one `observation` carrying a
//! `detection`: the radar, the bearing (THETA, from geographical north) and the slant range
//! (RHO). A radar never sends where it stands, so the operator declares it
//! ([`crate::sites::Sites`], keyed `cat048:<sac>/<sic>`); the target's position is then derived
//! from the site, bearing and range, and named as derived. A record with TYP 0 is not a
//! detection: any position in it is the tracker's extrapolation, carried as an extension only.
//!
//! Every item of the edition is read; RE and SP are carried as opaque bytes. A record that
//! frames correctly but is bad on its own is quarantined alone, with its own bytes.

use pidgin_core::envelope::{Altitude, Bearing, Class, Course, Detection, Range, Space};
use pidgin_core::{Envelope, Reason, ReasonCode, Tri};

use crate::asterix::K::{Chars, Hex, I, Octal, Spare, U};
use crate::asterix::{self, Category, FR, Item, Mapped, NOT_SENT, PT, Raw, Rec, Subs, rule};
use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec, derive};

pub struct Cat048;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "EUROCONTROL Specification for Surveillance Data Exchange, ASTERIX Part 4, Category 048: Monoradar Target Reports (EUROCONTROL-SPEC-0149-4), edition 1.32",
        url: "https://www.eurocontrol.int/publication/cat048-eurocontrol-specification-surveillance-data-exchange-asterix-part4",
    },
    asterix::PART_1,
];

/// I048/040 RHO: 1/256 NM per LSB.
const RHO_LSB_M: f64 = 1852.0 / 256.0;
/// I048/040 THETA and I048/200 heading: a full circle in LSBs.
const CIRCLE: i64 = 1 << 16;
/// I048/200 groundspeed: 2^-14 NM/s per LSB.
const GSP_LSB_MPS: f64 = 1852.0 / 16_384.0;
/// I048/110: 25 ft per LSB, 0.3048 m per ft.
const HGT_LSB_M: f64 = 25.0 * 0.3048;
/// I048/140: 1/128 s per LSB; 24 h, which the specification allows.
const TOD_MAX: i64 = 86_400 * 128;
/// I048/030: the Mode S address is duplicated or illegal.
const BAD_ADDRESS: u8 = 16;

/// The taxonomy of [`CLASS_CODES`] and [`CLASS_FLAGS`].
const TAXONOMY: &str = "ASTERIX CAT048";
/// The I048/030 codes that say what the return is, or that it is no true target, in the
/// specification's words. The others describe the plot's processing and stay extensions.
const CLASS_CODES: &[(u8, &str)] = &[
    (1, "Multipath Reply (Reflection)"),
    (2, "Reply due to sidelobe interrogation/reception"),
    (3, "Split plot"),
    (4, "Second time around reply"),
    (5, "Angel"),
    (6, "Slow moving target correlated with road infrastructure (terrestrial vehicle)"),
    (7, "Fixed PSR plot"),
    (10, "Phantom SSR plot"),
    (19, "Birds"),
    (20, "Flock of Birds"),
    (23, "Plot potentially caused by Wind Turbine"),
    (24, "Helicopter"),
];
/// The flags that say the same, when set.
const CLASS_FLAGS: &[(&str, &str)] = &[
    ("I020/SIM", "Simulated target report"),
    ("I020/TST", "Test target report"),
    ("I020/RAB", "Report from field monitor (fixed transponder)"),
    ("I170/GHO", "Ghost target track"),
];

const REPORT: &[Subs] = &[
    &[("TYP", U(3)), ("SIM", U(1)), ("RDP", U(1)), ("SPI", U(1)), ("RAB", U(1))],
    &[("TST", U(1)), ("ERR", U(1)), ("XPP", U(1)), ("ME", U(1)), ("MI", U(1)), ("FOE_FRI", U(2))],
    &[
        ("ADSB/EP", U(1)),
        ("ADSB/VAL", U(1)),
        ("SCN/EP", U(1)),
        ("SCN/VAL", U(1)),
        ("PAI/EP", U(1)),
        ("PAI/VAL", U(1)),
        ("ADSB/spare", Spare(1)),
    ],
    &[("ACASXV/EP", U(1)), ("ACASXV/VAL", U(4)), ("POXPR/EP", U(1)), ("POXPR/VAL", U(1))],
    &[
        ("POACT/EP", U(1)),
        ("POACT/VAL", U(1)),
        ("DTFXPR/EP", U(1)),
        ("DTFXPR/VAL", U(1)),
        ("DTFACT/EP", U(1)),
        ("DTFACT/VAL", U(1)),
        ("DTFACT/spare", Spare(1)),
    ],
    &[("IRMXPR/EP", U(1)), ("IRMXPR/VAL", U(1)), ("IRMACT/EP", U(1)), ("IRMACT/VAL", U(1)), ("IRMACT/spare", Spare(3))],
];
const TRACK_STATUS: &[Subs] = &[
    &[("CNF", U(1)), ("RAD", U(2)), ("DOU", U(1)), ("MAH", U(1)), ("CDM", U(2))],
    &[("TRE", U(1)), ("GHO", U(1)), ("SUP", U(1)), ("TCC", U(1)), ("spare", Spare(3))],
];
const PLOT: &[Item] = &[
    Item::Fixed("I130", &[("SRL", U(8))]),
    Item::Fixed("I130", &[("SRR", U(8))]),
    Item::Fixed("I130", &[("SAM", I(8))]),
    Item::Fixed("I130", &[("PRL", U(8))]),
    Item::Fixed("I130", &[("PAM", I(8))]),
    Item::Fixed("I130", &[("RPD", I(8))]),
    Item::Fixed("I130", &[("APD", I(8))]),
];
const DOPPLER: &[Item] = &[
    Item::Fixed("I120/CAL", &[("D", U(1)), ("spare", Spare(5)), ("CAL", I(10))]),
    Item::Repetitive("I120/RDS", &[("DOP", U(16)), ("AMB", U(16)), ("FRQ", U(16))]),
];

const CAT048: Category = Category { number: 48, edition: "1.32", uap: UAP };
/// The UAP, FRN 1 to 28 (Table 2 of the category specification).
const UAP: &[Item] = &[
    Item::Fixed("I010", &[("SAC", U(8)), ("SIC", U(8))]),
    Item::Fixed("I140", &[("TOD", U(24))]),
    Item::Extended("I020", REPORT),
    Item::Fixed("I040", &[("RHO", U(16)), ("THETA", U(16))]),
    Item::Fixed("I070", &[("V", U(1)), ("G", U(1)), ("L", U(1)), ("spare", Spare(1)), ("MODE3A", Octal)]),
    Item::Fixed("I090", &[("V", U(1)), ("G", U(1)), ("FL", I(14))]),
    Item::Compound("I130", PLOT),
    Item::Fixed("I220", &[("ADDR", U(24))]),
    Item::Fixed("I240", &[("CHARS", Chars)]),
    Item::Repetitive("I250", &[("DATA", Hex(7)), ("BDS1", U(4)), ("BDS2", U(4))]),
    Item::Fixed("I161", &[("spare", Spare(4)), ("TRK", U(12))]),
    Item::Fixed("I042", &[("X", I(16)), ("Y", I(16))]),
    Item::Fixed("I200", &[("GSP", U(16)), ("HDG", U(16))]),
    Item::Extended("I170", TRACK_STATUS),
    Item::Fixed("I210", &[("SIGX", U(8)), ("SIGY", U(8)), ("SIGV", U(8)), ("SIGH", U(8))]),
    Item::Codes("I030"),
    Item::Fixed("I080", &[("spare", Spare(4)), ("QUALITY", U(12))]),
    Item::Fixed(
        "I100",
        &[
            ("V", U(1)),
            ("G", U(1)),
            ("code/spare", Spare(2)),
            ("MODEC", U(12)),
            ("quality/spare", Spare(4)),
            ("QUALITY", U(12)),
        ],
    ),
    Item::Fixed("I110", &[("spare", Spare(2)), ("HGT", I(14))]),
    Item::Compound("I120", DOPPLER),
    Item::Fixed(
        "I230",
        &[
            ("COM", U(3)),
            ("STAT", U(3)),
            ("SI", U(1)),
            ("spare", Spare(1)),
            ("MSSC", U(1)),
            ("ARC", U(1)),
            ("AIC", U(1)),
            ("B1A", U(1)),
            ("B1B", U(4)),
        ],
    ),
    Item::Fixed("I260", &[("RA", Hex(7))]),
    Item::Fixed("I055", &[("V", U(1)), ("G", U(1)), ("L", U(1)), ("MODE1", U(5))]),
    Item::Fixed("I050", &[("V", U(1)), ("G", U(1)), ("L", U(1)), ("spare", Spare(1)), ("MODE2", Octal)]),
    Item::Fixed("I065", &[("spare", Spare(3)), ("QUALITY", U(5))]),
    Item::Fixed("I060", &[("spare", Spare(4)), ("QUALITY", U(12))]),
    Item::Explicit("SP"),
    Item::Explicit("RE"),
];

const EXTENT_NOT_SENT: &str = "This extent was not sent; the extension is omitted, never defaulted to 0";

const FIELDS: &[FieldRule] = &[
    rule!(
        "/cat",
        FR,
        "Data category, one octet; 48 for monoradar target reports",
        [special("other", Means::Rejected, "Not a CAT048 data block")]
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
            special("past FRN 28", Means::Rejected, "An FSPEC longer than four octets"),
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
        "I048/010 System Area Code; with SIC names the radar, cat048:<sac>/<sic>: the originator, detection.sensor.id, and the key of the operator's sensor_sites entry that says where the radar stands",
        [special("missing", Means::Rejected, "I048/010 shall be present in every record")]
    ),
    rule!(
        "/records/*/I010/SIC",
        Target::Primitive("provenance.originator"),
        "I048/010 System Identification Code",
        [special("missing", Means::Rejected, "I048/010 shall be present in every record")]
    ),
    rule!(
        "/records/*/I020/TYP",
        PT,
        "I048/020 first part TYP: 0 no detection, 1 PSR, 2 SSR, 3 SSR + PSR, 4 Mode S All-Call, 5 Mode S Roll-Call, 6 All-Call + PSR, 7 Roll-Call + PSR. A detection's modality is radar for every one",
        [
            special("missing", Means::Rejected, "I048/020 shall be present in every record"),
            special(
                "0",
                Means::Absent,
                "No detection: the detection group is omitted, and any position in I048/040 is extrapolated, so it is never passed on as measured"
            )
        ]
    ),
    rule!("/records/*/I020/SIM", PT, "I048/020 SIM: 0 actual, 1 simulated target report; when 1 also a class"),
    rule!("/records/*/I020/RDP", PT, "I048/020 RDP: 0 chain 1, 1 chain 2"),
    rule!("/records/*/I020/SPI", PT, "I048/020 SPI: 1 Special Position Identification"),
    rule!(
        "/records/*/I020/RAB",
        PT,
        "I048/020 RAB: 0 aircraft transponder, 1 field monitor (fixed transponder); when 1 also a class"
    ),
    rule!(
        "/records/*/I020/TST",
        PT,
        "I048/020 first extension TST: 0 real, 1 test target report; when 1 also a class",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!(
        "/records/*/I020/ERR",
        PT,
        "I048/020 ERR: 1 the range is beyond what I048/040 can hold and is sent in the Reserved Expansion Field, which is not read",
        [special("1", Means::Absent, "detection.range is omitted and no position is derived; RHO is carried as sent")]
    ),
    rule!("/records/*/I020/XPP", PT, "I048/020 XPP: 1 X-Pulse present"),
    rule!("/records/*/I020/ME", PT, "I048/020 ME: 1 military emergency"),
    rule!("/records/*/I020/MI", PT, "I048/020 MI: 1 military identification"),
    rule!(
        "/records/*/I020/FOE_FRI",
        PT,
        "I048/020 FOE/FRI: Mode 4, 0 no interrogation, 1 friendly target, 2 unknown target, 3 no reply. Carried as sent, never read as an affiliation"
    ),
    rule!(
        "/records/*/I020/ADSB/EP",
        PT,
        "I048/020 ADSB: 1 the element is populated",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!(
        "/records/*/I020/ADSB/VAL",
        PT,
        "I048/020 ADSB value: on-site ADS-B information, 0 not available, 1 available; meaningful only when populated"
    ),
    rule!("/records/*/I020/SCN/EP", PT, "I048/020 SCN: 1 the element is populated"),
    rule!(
        "/records/*/I020/SCN/VAL",
        PT,
        "I048/020 SCN value: Surveillance Cluster Network information, 0 not available, 1 available; meaningful only when populated"
    ),
    rule!("/records/*/I020/PAI/EP", PT, "I048/020 PAI: 1 the element is populated"),
    rule!(
        "/records/*/I020/PAI/VAL",
        PT,
        "I048/020 PAI value: Passive Acquisition Interface information, 0 not available, 1 available; meaningful only when populated"
    ),
    rule!(
        "/records/*/I020/ADSB/spare",
        FR,
        "I048/020 second extension bit 2, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I020/ACASXV/EP",
        PT,
        "I048/020 ACASXV: 1 the element is populated",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!(
        "/records/*/I020/ACASXV/VAL",
        PT,
        "I048/020 ACASXV value: ACAS extended version, 0 non-extended, 1 Xa version 1, 2 Xu version 1, 3 to 15 reserved; meaningful only when populated"
    ),
    rule!("/records/*/I020/POXPR/EP", PT, "I048/020 POXPR: 1 the element is populated"),
    rule!(
        "/records/*/I020/POXPR/VAL",
        PT,
        "I048/020 POXPR value: Phase Overlay transponder capability, 0 not supported, 1 supported; meaningful only when populated"
    ),
    rule!(
        "/records/*/I020/POACT/EP",
        PT,
        "I048/020 POACT: 1 the element is populated",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!(
        "/records/*/I020/POACT/VAL",
        PT,
        "I048/020 POACT value: Phase Overlay in the current plot, 0 not active, 1 active; meaningful only when populated"
    ),
    rule!("/records/*/I020/DTFXPR/EP", PT, "I048/020 DTFXPR: 1 the element is populated"),
    rule!(
        "/records/*/I020/DTFXPR/VAL",
        PT,
        "I048/020 DTFXPR value: Basic Dataflash transponder capability, 0 not supported, 1 supported; meaningful only when populated"
    ),
    rule!("/records/*/I020/DTFACT/EP", PT, "I048/020 DTFACT: 1 the element is populated"),
    rule!(
        "/records/*/I020/DTFACT/VAL",
        PT,
        "I048/020 DTFACT value: Basic Dataflash in the current plot, 0 not active, 1 active; meaningful only when populated"
    ),
    rule!(
        "/records/*/I020/DTFACT/spare",
        FR,
        "I048/020 fourth extension bit 2, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I020/IRMXPR/EP",
        PT,
        "I048/020 IRMXPR: 1 the element is populated",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!(
        "/records/*/I020/IRMXPR/VAL",
        PT,
        "I048/020 IRMXPR value: Interrogation/Reply Monitoring transponder capability, 0 not capable, 1 capable; meaningful only when populated"
    ),
    rule!("/records/*/I020/IRMACT/EP", PT, "I048/020 IRMACT: 1 the element is populated"),
    rule!(
        "/records/*/I020/IRMACT/VAL",
        PT,
        "I048/020 IRMACT value: Interrogation/Reply Monitoring in the current plot, 0 not active, 1 active; meaningful only when populated"
    ),
    rule!(
        "/records/*/I020/IRMACT/spare",
        FR,
        "I048/020 fifth extension bits 4 to 2, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I020/FX/*",
        FR,
        "I048/020 FX bit of the first part and of each extension; rebuilt from the extensions present",
        [special(
            "set on the fifth extension",
            Means::Rejected,
            "Edition 1.32 defines five extensions; a sixth cannot be read"
        )]
    ),
    rule!(
        "/records/*/I030/codes",
        PT,
        "I048/030 Warning/Error Conditions and Target Classification: seven-bit codes in the order sent. The source of truth for detection.classes",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("0", Means::Value, "Not defined, never used; carried as sent"),
            special("64 to 127", Means::Value, "The manufacturer's own; carried as sent")
        ]
    ),
    rule!(
        "/records/*/I030/derived_classes",
        Target::Primitive("detection.classes"),
        "Not a source field: the I048/030 codes that say what the return is or that it is not a true target (1 to 7, 10, 19, 20, 23, 24), in the specification's words, with SIM, TST, RAB and GHO when set. No confidence: the source sends none. The encoder writes the codes and flags, not the classes",
        [special("missing", Means::Absent, "No such code or flag: detection.classes is omitted")]
    ),
    rule!(
        "/records/*/I040/RHO",
        Target::Primitive("detection.range"),
        "I048/040 RHO, slant range from the radar, 1/256 NM, converted to m",
        [
            special(
                "missing",
                Means::Rejected,
                "I048/040 shall be sent when there is a detection; with TYP 0 it may be left out"
            ),
            special("TYP 0", Means::Absent, "An extrapolated position: carried as an extension, never as a range"),
            special(
                "ERR 1",
                Means::Absent,
                "The range is beyond RHO's maximum: carried as an extension, never as a range"
            )
        ]
    ),
    rule!(
        "/records/*/I040/THETA",
        Target::Primitive("detection.bearing"),
        "I048/040 THETA, azimuth from local geographical north at the radar, 360/2^16 degree, so the reference is true. The specification gives no error for it",
        [special("TYP 0", Means::Absent, "An extrapolated position: carried as an extension, never as a bearing")]
    ),
    rule!(
        "/records/*/I040/derived_position",
        Target::Primitive("space.position"),
        "Not a source field: the target position computed from the radar's declared site, THETA and RHO, named as derived in the provenance chain. No elevation is sent, so the slant range is used as the ground distance, which puts a high, close target too far out. The encoder writes RHO and THETA and refuses a position that no longer agrees with them",
        [special(
            "missing",
            Means::Absent,
            "No range, or no sensor_sites entry for the radar: space.position is omitted"
        )]
    ),
    rule!(
        "/records/*/I042/X",
        PT,
        "I048/042 Calculated Position in Cartesian Co-ordinates X, 1/128 NM, two's complement; not mapped, the projection is the radar's own",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I042/Y", PT, "I048/042 Y, 1/128 NM, two's complement"),
    rule!(
        "/records/*/I050/V",
        PT,
        "I048/050 V: 0 code validated, 1 not validated",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I050/G", PT, "I048/050 G: 1 garbled code"),
    rule!("/records/*/I050/L", PT, "I048/050 L: 0 from the transponder's reply, 1 smoothed by a local tracker"),
    rule!(
        "/records/*/I050/spare",
        FR,
        "I048/050 bit 13, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!("/records/*/I050/MODE2", PT, "I048/050 Mode 2 code, carried as four octal digits"),
    rule!(
        "/records/*/I055/V",
        PT,
        "I048/055 V: 0 code validated, 1 not validated",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I055/G", PT, "I048/055 G: 1 garbled code"),
    rule!("/records/*/I055/L", PT, "I048/055 L: 0 from the transponder's reply, 1 smoothed by a local tracker"),
    rule!("/records/*/I055/MODE1", PT, "I048/055 Mode 1 code, bits A4 A2 A1 B2 B1 as one number"),
    rule!(
        "/records/*/I060/spare",
        FR,
        "I048/060 bits 16 to 13, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I060/QUALITY",
        PT,
        "I048/060 Mode 2 pulse confidence, one bit a pulse, 1 low quality",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I065/spare",
        FR,
        "I048/065 bits 8 to 6, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I065/QUALITY",
        PT,
        "I048/065 Mode 1 pulse confidence, one bit a pulse, 1 low quality",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I070/V",
        PT,
        "I048/070 V: 0 code validated, 1 not validated",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I070/G", PT, "I048/070 G: 1 garbled code"),
    rule!("/records/*/I070/L", PT, "I048/070 L: 0 from the transponder's reply, 1 not extracted during the last scan"),
    rule!(
        "/records/*/I070/spare",
        FR,
        "I048/070 bit 13, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!("/records/*/I070/MODE3A", PT, "I048/070 Mode 3/A code, carried as four octal digits"),
    rule!(
        "/records/*/I080/spare",
        FR,
        "I048/080 bits 16 to 13, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I080/QUALITY",
        PT,
        "I048/080 Mode 3/A pulse confidence, one bit a pulse, 1 low quality",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I090/V",
        PT,
        "I048/090 V: 0 code validated, 1 not validated",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I090/G", PT, "I048/090 G: 1 garbled code"),
    rule!(
        "/records/*/I090/FL",
        PT,
        "I048/090 Flight Level, 1/4 FL, two's complement; barometric, so not mapped to space.altitude"
    ),
    rule!(
        "/records/*/I100/V",
        PT,
        "I048/100 V: 0 code validated, 1 not validated",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I100/G", PT, "I048/100 G: 1 garbled code"),
    rule!(
        "/records/*/I100/code/spare",
        FR,
        "I048/100 bits 30 and 29, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I100/quality/spare",
        FR,
        "I048/100 bits 16 to 13, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!("/records/*/I100/MODEC", PT, "I048/100 Mode C reply in Gray notation, twelve pulse bits as sent"),
    rule!("/records/*/I100/QUALITY", PT, "I048/100 Mode C pulse confidence, one bit a pulse, 1 low quality"),
    rule!(
        "/records/*/I110/spare",
        FR,
        "I048/110 bits 16 and 15, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I110/HGT",
        Target::Primitive("space.altitude"),
        "I048/110 Height Measured by a 3D Radar, 25 ft, two's complement, converted to m. The specification measures it from mean sea level, so the reference is MSL",
        [special("missing", Means::Absent, "I048/110 not sent: space.altitude is omitted")]
    ),
    rule!(
        "/records/*/I120/presence",
        FR,
        "I048/120 primary subfield, one bit a subfield; rebuilt from the subfields present",
        [
            special(
                "bits 6 to 1",
                Means::Rejected,
                "Edition 1.32 defines no such subfield, so what follows cannot be read"
            ),
            special(
                "0",
                Means::Value,
                "No subfield, so no data; the encoder leaves the item out and the round trip names the difference"
            )
        ]
    ),
    rule!(
        "/records/*/I120/CAL/D",
        PT,
        "I048/120 Calculated Doppler Speed D: 0 valid, 1 doubtful",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I120/CAL/spare",
        FR,
        "I048/120 Calculated Doppler Speed bits 15 to 11, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I120/CAL/CAL",
        PT,
        "I048/120 Calculated Doppler Speed, 1 m/s, two's complement. The sign is the radar maker's choice, so it is not mapped"
    ),
    rule!(
        "/records/*/I120/RDS/REP",
        FR,
        "I048/120 Raw Doppler Speed repetition factor; rebuilt",
        [special(
            "0",
            Means::Value,
            "No repetitions, so no data; the encoder leaves the item out and the round trip names the difference"
        )]
    ),
    rule!(
        "/records/*/I120/RDS/*/DOP",
        PT,
        "I048/120 Raw Doppler Speed DOP, 1 m/s, sixteen bits; the specification does not say they are signed",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I120/RDS/*/AMB", PT, "I048/120 Raw Doppler Speed AMB, ambiguity range, 1 m/s"),
    rule!("/records/*/I120/RDS/*/FRQ", PT, "I048/120 Raw Doppler Speed FRQ, transmitter frequency, 1 MHz"),
    rule!(
        "/records/*/I130/presence",
        FR,
        "I048/130 primary subfield, one bit a subfield; rebuilt from the subfields present",
        [
            special("bit 1", Means::Rejected, "Edition 1.32 defines no second octet, so what follows cannot be read"),
            special(
                "0",
                Means::Value,
                "No subfield, so no data; the encoder leaves the item out and the round trip names the difference"
            )
        ]
    ),
    rule!(
        "/records/*/I130/SRL",
        PT,
        "I048/130 SSR plot runlength, 360/2^13 degree",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I130/SRR",
        PT,
        "I048/130 number of received (M)SSR replies",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I130/SAM",
        PT,
        "I048/130 amplitude of the (M)SSR reply, 1 dBm, two's complement",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I130/PRL",
        PT,
        "I048/130 primary plot runlength, 360/2^13 degree",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I130/PAM",
        PT,
        "I048/130 amplitude of the primary plot, 1 dBm, two's complement",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I130/RPD",
        PT,
        "I048/130 range difference PSR minus SSR, 1/256 NM, two's complement",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("127", Means::Value, "The maximum means the maximum or more: a bound, carried as sent")
        ]
    ),
    rule!(
        "/records/*/I130/APD",
        PT,
        "I048/130 azimuth difference PSR minus SSR, 360/2^14 degree, two's complement",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("127", Means::Value, "The maximum means the maximum or more: a bound, carried as sent")
        ]
    ),
    rule!(
        "/records/*/I140/TOD",
        PT,
        "I048/140 Time of Day: UTC seconds since the last midnight, 1/128 s. A time of day only, no date, so time.observed_at is unknown: a date is never inferred",
        [
            special(
                "missing",
                Means::Absent,
                "Left out only when every time source of the radar failed; the extension is omitted"
            ),
            special("more than 11059200", Means::Rejected, "Past 24 h, the specification's maximum")
        ]
    ),
    rule!(
        "/records/*/I161/spare",
        FR,
        "I048/161 bits 16 to 13, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I161/TRK",
        Target::Primitive("identity.native_id"),
        "I048/161 Track Number, 12 bits, written as a decimal string; the entity ID is cat048:<sac>/<sic>/<track number>",
        [special(
            "missing",
            Means::Absent,
            "A plot, not a track: the ID is mode-s/<address> from I048/220 when it has one, else plot/<TOD>/<RHO>/<THETA>, which names this one report"
        )]
    ),
    rule!(
        "/records/*/I170/CNF",
        PT,
        "I048/170 first part CNF: 0 confirmed, 1 tentative track",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I170/RAD",
        PT,
        "I048/170 RAD: sensors maintaining the track, 0 combined, 1 PSR, 2 SSR/Mode S",
        [special("3", Means::Value, "Invalid; carried as sent")]
    ),
    rule!("/records/*/I170/DOU", PT, "I048/170 DOU: 1 low confidence in the plot to track association"),
    rule!("/records/*/I170/MAH", PT, "I048/170 MAH: 1 horizontal manoeuvre sensed"),
    rule!("/records/*/I170/CDM", PT, "I048/170 CDM: 0 maintaining, 1 climbing, 2 descending, 3 unknown"),
    rule!(
        "/records/*/I170/TRE",
        PT,
        "I048/170 first extent TRE: 1 last report for the track",
        [special("missing", Means::Absent, EXTENT_NOT_SENT)]
    ),
    rule!("/records/*/I170/GHO", PT, "I048/170 GHO: 1 ghost target track; when 1 also a class"),
    rule!("/records/*/I170/SUP", PT, "I048/170 SUP: 1 track maintained with a neighbouring node's information"),
    rule!(
        "/records/*/I170/TCC",
        PT,
        "I048/170 TCC: 0 tracked in the radar plane, 1 slant range corrected and projected"
    ),
    rule!(
        "/records/*/I170/spare",
        FR,
        "I048/170 first extent bits 4 to 2, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!(
        "/records/*/I170/FX/*",
        FR,
        "I048/170 FX bit of the first part and of the extent; rebuilt from the extents present",
        [special(
            "set on the first extent",
            Means::Rejected,
            "Edition 1.32 defines one extent; a second cannot be read"
        )]
    ),
    rule!(
        "/records/*/I200/GSP",
        Target::Primitive("space.speed"),
        "I048/200 calculated groundspeed, 2^-14 NM/s, converted to m/s",
        [special("missing", Means::Absent, "I048/200 not sent: space.speed is omitted")]
    ),
    rule!(
        "/records/*/I200/HDG",
        Target::Primitive("space.course"),
        "I048/200 calculated heading, 360/2^16 degree, the direction of the calculated track velocity from geographical north at the aircraft, so a true course",
        [special("missing", Means::Absent, "I048/200 not sent: space.course is omitted")]
    ),
    rule!(
        "/records/*/I210/SIGX",
        PT,
        "I048/210 Track Quality, standard deviation of X, 1/128 NM",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I210/SIGY", PT, "I048/210 Track Quality, standard deviation of Y, 1/128 NM"),
    rule!("/records/*/I210/SIGV", PT, "I048/210 Track Quality, standard deviation of groundspeed, 2^-14 NM/s"),
    rule!("/records/*/I210/SIGH", PT, "I048/210 Track Quality, standard deviation of heading, 360/2^12 degree"),
    rule!(
        "/records/*/I220/ADDR",
        PT,
        "I048/220 24-bit Mode S address, as a number; also the entity ID, in hex, of a report with no track number",
        [
            special("missing", Means::Absent, NOT_SENT),
            special("0", Means::Value, "Names no aircraft, so never an entity ID; carried as sent"),
            special(
                "I048/030 code 16",
                Means::Value,
                "The radar says the address is duplicated or illegal, so it is not used as an entity ID; carried as sent"
            )
        ]
    ),
    rule!(
        "/records/*/I230/COM",
        PT,
        "I048/230 COM: communications capability, 0 to 4",
        [special("missing", Means::Absent, NOT_SENT), special("5 to 7", Means::Value, "Not assigned; carried as sent")]
    ),
    rule!(
        "/records/*/I230/STAT",
        PT,
        "I048/230 STAT: flight status 0 to 5",
        [
            special("6", Means::Value, "Not assigned; carried as sent"),
            special("7", Means::Value, "Unknown; carried as sent")
        ]
    ),
    rule!("/records/*/I230/SI", PT, "I048/230 SI: 0 SI-code capable, 1 II-code capable"),
    rule!(
        "/records/*/I230/spare",
        FR,
        "I048/230 bit 9, spare, set to 0; written as 0",
        [special("non-zero", Means::Value, "Carries no data; the round trip names it as a difference")]
    ),
    rule!("/records/*/I230/MSSC", PT, "I048/230 MSSC: 1 Mode S specific services"),
    rule!("/records/*/I230/ARC", PT, "I048/230 ARC: altitude reporting, 0 100 ft, 1 25 ft"),
    rule!("/records/*/I230/AIC", PT, "I048/230 AIC: 1 aircraft identification capability"),
    rule!("/records/*/I230/B1A", PT, "I048/230 B1A: BDS 1,0 bit 16"),
    rule!("/records/*/I230/B1B", PT, "I048/230 B1B: BDS 1,0 bits 37 to 40"),
    rule!(
        "/records/*/I240/CHARS",
        PT,
        "I048/240 Aircraft Identification, eight 6-bit character codes carried as codes: the character table is in ICAO Annex 10, which is not a public document, so the codes are not turned into text",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!(
        "/records/*/I250/REP",
        FR,
        "I048/250 repetition factor; rebuilt",
        [special(
            "0",
            Means::Value,
            "No repetitions, so no data; the encoder leaves the item out and the round trip names the difference"
        )]
    ),
    rule!(
        "/records/*/I250/*/DATA",
        PT,
        "I048/250 BDS register contents, 56 bits, carried as lowercase hex; not interpreted",
        [special("missing", Means::Absent, NOT_SENT)]
    ),
    rule!("/records/*/I250/*/BDS1", PT, "I048/250 BDS register address 1"),
    rule!("/records/*/I250/*/BDS2", PT, "I048/250 BDS register address 2"),
    rule!(
        "/records/*/I260/RA",
        PT,
        "I048/260 ACAS Resolution Advisory Report, 56 bits, carried as lowercase hex; not interpreted",
        [special("missing", Means::Absent, NOT_SENT)]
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

impl Adapter for Cat048 {
    fn id(&self) -> &'static str {
        "cat048"
    }
    fn content_type(&self) -> &'static str {
        "application/octet-stream"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/cat048.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let records = asterix::read(&CAT048, src)?;
        let decoded = records.iter().enumerate().map(|(i, rec)| {
            let p = format!("/records/{i}");
            match record(self, rec, &p, ctx) {
                Ok(r) => Decoded::Envelope(build::envelope(self, ctx, &rec.bytes, i, r)),
                Err(reasons) => Decoded::Quarantined { raw: rec.bytes.clone(), reasons },
            }
        });
        Ok(decoded.collect())
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let out = asterix::write(&CAT048, envelopes, |env, _| mapped(self, env))?;
        // The classes are not written: the codes and flags carried as extensions give them.
        for (rec, env) in asterix::read(&CAT048, &out)?.iter().zip(envelopes) {
            if matches!(&env.detection, Tri::Present(d) if d.classes != classes(rec)) {
                let detail = "not the classes the carried I048/020, 030 and 170 give";
                return Err(vec![reason(ReasonCode::NotAllowedValue, "/detection/classes", detail)]);
            }
        }
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        asterix::source_fields(&CAT048, src)
    }
}

/// One record's primitives, or why it is bad on its own.
fn record(a: &Cat048, rec: &Rec, p: &str, ctx: &Context) -> Result<Record, Vec<Reason>> {
    let typ = rec.int("I020/TYP");
    let polar = rec.int("I040/RHO").zip(rec.int("I040/THETA"));
    let mut reasons = vec![];
    let mut missing = |item: &str, rule: &str| {
        let detail = format!("I048/{} shall be {rule}", &item[1..]);
        reasons.push(reason(ReasonCode::MissingRequired, &format!("{p}/{item}"), detail));
    };
    let radar = rec.int("I010/SAC").zip(rec.int("I010/SIC"));
    if radar.is_none() {
        missing("I010", "present in every record");
    }
    if typ.is_none() {
        missing("I020", "present in every record");
    }
    if typ.is_some_and(|t| t != 0) && polar.is_none() {
        missing("I040", "sent when there is a detection");
    }
    if let Some(tod) = rec.int("I140/TOD").filter(|t| *t > TOD_MAX) {
        let detail = format!("{tod} is more than 24 h after midnight");
        reasons.push(reason(ReasonCode::OutOfRange, &format!("{p}/I140/TOD"), detail));
    }
    let Some((sac, sic)) = radar.filter(|_| reasons.is_empty()) else { return Err(reasons) };
    let radar = format!("cat048:{sac}/{sic}");

    let mut carried = vec!["I010/SAC", "I010/SIC", "I161/TRK", "I110/HGT", "I200/GSP", "I200/HDG"];
    let detection = polar.filter(|_| typ != Some(0)).map(|(rho, theta)| {
        carried.push("I040/THETA");
        // ERR: the true range is past RHO's maximum.
        let range = if rec.int("I020/ERR") == Some(1) {
            Tri::Absent
        } else {
            carried.push("I040/RHO");
            Tri::Present(Range { value_m: rho as f64 * RHO_LSB_M, error: Tri::Absent })
        };
        Detection {
            modality: Tri::Present("radar".into()),
            sensor: Tri::Present(ctx.sensor_sites.sensor(radar.clone())),
            bearing: Tri::Present(Bearing {
                azimuth_deg: degrees(theta),
                reference: Tri::Present("true".into()),
                elevation_deg: Tri::Absent,
                error: Tri::Absent,
            }),
            range,
            signal: Tri::Absent,
            classes: classes(rec),
            classifier: Tri::Absent,
        }
    });

    let mut derived = vec![];
    let position = detection.as_ref().and_then(|d| derive::range_bearing_to_position(a, d)).map(|(position, hop)| {
        derived.push(hop);
        position
    });
    let altitude =
        rec.int("I110/HGT").map(|h| Altitude { value_m: h as f64 * HGT_LSB_M, reference: Tri::Present("MSL".into()) });
    let velocity = rec.int("I200/GSP").zip(rec.int("I200/HDG"));
    let space = (position.is_some() || altitude.is_some() || velocity.is_some()).then(|| Space {
        datum: Tri::Present("WGS84".into()),
        position: position.map_or(Tri::Absent, Tri::Present),
        altitude: altitude.map_or(Tri::Absent, Tri::Present),
        course: velocity.map_or(Tri::Absent, |(_, h)| {
            Tri::Present(Course { value_deg: degrees(h), reference: Tri::Present("true".into()) })
        }),
        speed_mps: velocity.map_or(Tri::Absent, |(s, _)| Tri::Present(s as f64 * GSP_LSB_MPS)),
    });
    let native_id = native_id(rec);
    Ok(Record {
        entity_id: format!("{radar}/{native_id}"),
        kind: "observation",
        native_id,
        observed_at: Tri::Unknown,
        source_clock: Tri::Absent,
        valid_until: Tri::Absent,
        space: space.map_or(Tri::Absent, Tri::Present),
        uncertainty: Tri::Absent,
        detection: detection.map_or(Tri::Absent, Tri::Present),
        derived,
        originator: Tri::Present(radar),
        extensions: rec.extensions(p, &carried),
    })
}

fn degrees(lsb: i64) -> f64 {
    lsb as f64 * 360.0 / CIRCLE as f64
}

/// The I048/030 codes.
fn codes(rec: &Rec) -> &[u8] {
    match rec.get("I030/codes") {
        Some(Raw::Codes(c)) => c,
        _ => &[],
    }
}

/// The radar's track number; for a plot, the Mode S address, else the plot's own time and place.
fn native_id(rec: &Rec) -> String {
    if let Some(track) = rec.int("I161/TRK") {
        return track.to_string();
    }
    match rec.int("I220/ADDR") {
        Some(address) if address != 0 && !codes(rec).contains(&BAD_ADDRESS) => format!("mode-s/{address:06x}"),
        _ => {
            let part = |f| rec.int(f).map_or("-".to_owned(), |v| v.to_string());
            format!("plot/{}/{}/{}", part("I140/TOD"), part("I040/RHO"), part("I040/THETA"))
        }
    }
}

fn classes(rec: &Rec) -> Tri<Vec<Class>> {
    let coded = codes(rec).iter().filter_map(|c| CLASS_CODES.iter().find(|(n, _)| n == c));
    let flagged = CLASS_FLAGS.iter().filter(|(f, _)| rec.int(f) == Some(1));
    let classes: Vec<Class> = coded
        .map(|(_, label)| label)
        .chain(flagged.map(|(_, label)| label))
        .map(|label| Class {
            label: (*label).to_owned(),
            taxonomy: Tri::Present(TAXONOMY.to_owned()),
            confidence: Tri::Absent,
        })
        .collect();
    if classes.is_empty() { Tri::Absent } else { Tri::Present(classes) }
}

/// The fields the primitives carry.
fn mapped(a: &Cat048, env: &Envelope) -> Result<Mapped, Reason> {
    let refuse = |path: &str, detail: &str| Err(reason(ReasonCode::NotAllowedValue, path, detail));
    let lsb = |deg: f64| ((deg / 360.0 * CIRCLE as f64).round() as i64).rem_euclid(CIRCLE);
    let is = |reference: &Tri<String>, want: &str| matches!(reference, Tri::Present(r) if r == want);

    let radar = match &env.provenance.originator {
        Tri::Present(o) => o
            .strip_prefix("cat048:")
            .and_then(|s| s.split_once('/'))
            .and_then(|(sac, sic)| Some((sac.parse().ok()?, sic.parse().ok()?))),
        _ => None,
    };
    let Some((sac, sic)) = radar else {
        return Err(reason(ReasonCode::BadFormat, "/provenance/originator", "expected cat048:<sac>/<sic>"));
    };
    let mut out = Mapped::from([("I010/SAC", sac), ("I010/SIC", sic)]);
    // A plot's ID is not a number: it repeats fields the extensions carry.
    if let Ok(track) = build::native_id(env, a.id())?.parse() {
        out.insert("I161/TRK", track);
    }
    let mut derived = None;
    if let Tri::Present(d) = &env.detection {
        match &d.bearing {
            Tri::Present(b) if is(&b.reference, "true") => out.insert("I040/THETA", lsb(b.azimuth_deg)),
            _ => return refuse("/detection/bearing", "I048/040 is a known bearing from true north"),
        };
        match &d.range {
            Tri::Present(r) => {
                out.insert("I040/RHO", (r.value_m / RHO_LSB_M).round() as i64);
            }
            // Past RHO's maximum: what was sent is an extension.
            Tri::Absent => {}
            Tri::Unknown => return refuse("/detection/range", "I048/040 has no unknown value"),
        }
        derived = derive::range_bearing_to_position(a, d).map(|(position, _)| position);
    }
    let position = match &env.space {
        Tri::Present(s) => &s.position,
        _ => &Tri::Absent,
    };
    match (position, derived) {
        (Tri::Absent, None) => {}
        (Tri::Present(p), Some(d)) if *p == d => {}
        _ => return refuse("/space/position", "not the one the range, bearing and radar site in the record give"),
    }
    let Tri::Present(s) = &env.space else { return Ok(out) };
    match &s.altitude {
        Tri::Absent => {}
        Tri::Present(h) if is(&h.reference, "MSL") => {
            out.insert("I110/HGT", (h.value_m / HGT_LSB_M).round() as i64);
        }
        _ => return refuse("/space/altitude", "I048/110 is a known height above mean sea level"),
    }
    match (&s.speed_mps, &s.course) {
        (Tri::Absent, Tri::Absent) => {}
        (Tri::Present(v), Tri::Present(c)) if is(&c.reference, "true") => {
            out.extend([("I200/GSP", (v / GSP_LSB_MPS).round() as i64), ("I200/HDG", lsb(c.value_deg))]);
        }
        _ => return refuse("/space", "I048/200 is a known speed with a known true course"),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_uap_position_is_accounted_for() {
        asterix::check_table(&CAT048, FIELDS);
    }
}
