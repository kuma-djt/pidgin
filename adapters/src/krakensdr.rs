//! KrakenSDR: the direction-of-arrival rows its DOA software (krakensdr_doa) writes, one per
//! receiver channel (VFO), as the "Kraken App" output it serves at `DOA_value.html` and records
//! to its data file.
//!
//! One source unit is one document of rows, each row a line ending in a space and a newline, as
//! `kraken_sdr_signal_processor.py` writes it: the time in milliseconds since the Unix epoch, the
//! bearing, the confidence, the power, the frequency, the antenna arrangement, the latency, the
//! station ID, the station's latitude, longitude and heading twice, the text `GPS`, four reserved
//! `R` columns, then the DOA pseudo-spectrum. Each row is one detection; a bad row is quarantined
//! on its own and the others go on.
//!
//! The bearing is measured clockwise from the array's own front (`360 - theta_0`), so it is a
//! `sensor` bearing. KrakenSDR's own map adds the heading to it to point the line on a true-north
//! map (`calculate_end_lat_lng`), so the heading is read as the station's true heading, the way
//! TAK and ZMeta egress turn the bearing to true. Only a uniform circular array (`UCA`) carries
//! the heading in the record: a linear array cannot tell front from back, and a custom one names
//! no geometry, so their bearings stay relative to the array.
//!
//! KrakenSDR writes 0 for a station with no fix and for a heading it never had (its starting
//! value, and its value again when the GPS loses its fix), so 0, 0 is an unknown position and a
//! heading of 0 is unknown. The row does not say whether the position came from GPS or was typed
//! in, so its source is unknown. The confidence is the pseudo-spectrum's peak-to-average ratio in
//! dB, not a probability, and the power is uncalibrated: both are carried as written.
//! KrakenSDR's code is GPL-3.0; this adapter is written from its output format, not its code.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Bearing, Course, Detection, Level, Position, Sensor, Signal};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Krakensdr;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "krakensdr_doa: the Kraken App row (KrakenSDR Android App Output) in kraken_sdr_signal_processor.py",
        url: "https://github.com/krakenrf/krakensdr_doa/blob/2e1c4e6a918f649f62c1b7a5c4c98a8b1bdc7e59/_sdr/_signal_processing/kraken_sdr_signal_processor.py#L752-L784",
    },
    PublicSpec {
        title: "krakensdr_doa: calculate_end_lat_lng, the bearing line drawn at heading + (360 - theta_0) from true north",
        url: "https://github.com/krakenrf/krakensdr_doa/blob/2e1c4e6a918f649f62c1b7a5c4c98a8b1bdc7e59/_sdr/_signal_processing/kraken_sdr_signal_processor.py#L1232-L1246",
    },
    PublicSpec {
        title: "krakensdr_doa: update_location_and_timestamp, 0 for the position and heading with no GPS fix",
        url: "https://github.com/krakenrf/krakensdr_doa/blob/2e1c4e6a918f649f62c1b7a5c4c98a8b1bdc7e59/_sdr/_signal_processing/kraken_sdr_signal_processor.py#L1053-L1073",
    },
];

/// The columns before the pseudo-spectrum, by name; `LOCATION` and `RESERVED` are fixed text.
const COLUMNS: [&str; 17] = [
    "timestamp",
    "doa",
    "confidence",
    "power",
    "frequency",
    "antenna_arrangement",
    "latency",
    "station_id",
    "latitude",
    "longitude",
    "heading",
    "gps_heading",
    "location",
    "reserved/0",
    "reserved/1",
    "reserved/2",
    "reserved/3",
];
const LOCATION: &str = "GPS";
const RESERVED: &str = "R";
/// The only arrangement whose bearing points one way round the station.
const CIRCULAR: &str = "UCA";

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/*/timestamp",
        target: Target::Primitive("time.observed_at"),
        meaning: "Integer milliseconds since the Unix epoch: the end of the data frame the bearing was measured on, by the receiver's clock",
        specials: &[special("0", Means::Unknown, "no time: never a frame at the epoch")],
    },
    FieldRule {
        pointer: "/*/doa",
        target: Target::Primitive("detection.bearing"),
        meaning: "Degrees clockwise from the array's own front (360 - theta_0), the array offset already applied: a sensor bearing",
        specials: &[special(
            "360 or more, or below 0",
            Means::Value,
            "the same direction as its remainder modulo 360, which detection.bearing gets; the value as written is kept to rebuild the row",
        )],
    },
    FieldRule {
        pointer: "/*/confidence",
        target: Target::Passthrough,
        meaning: "The DOA pseudo-spectrum's peak-to-average power ratio in dB (calculate_doa_papr): higher is a sharper bearing. Not a probability",
        specials: &[],
    },
    FieldRule {
        pointer: "/*/power",
        target: Target::Primitive("detection.signal.level"),
        meaning: "The highest bin of the channel's power spectrum in dB, uncalibrated: a relative level",
        specials: &[special("-100", Means::Value, "the floor KrakenSDR clamps to: the signal may be weaker")],
    },
    FieldRule {
        pointer: "/*/frequency",
        target: Target::Primitive("detection.signal.frequency"),
        meaning: "The channel's centre frequency in Hz",
        specials: &[special("0 or below", Means::Rejected, "not a frequency")],
    },
    FieldRule {
        pointer: "/*/antenna_arrangement",
        target: Target::Passthrough,
        meaning: "ULA (linear), UCA (circular) or Custom. Only with UCA does the heading turn the bearing to true",
        specials: &[],
    },
    FieldRule {
        pointer: "/*/latency",
        target: Target::Passthrough,
        meaning: "Integer milliseconds the data frame took to capture",
        specials: &[],
    },
    FieldRule {
        pointer: "/*/station_id",
        target: Target::Primitive("detection.sensor.id"),
        meaning: "The station's name as its operator set it; KrakenSDR's default is NOCALL. Also provenance.originator, krakensdr:<id>",
        specials: &[special("empty", Means::Unknown, "no name set")],
    },
    FieldRule {
        pointer: "/*/latitude",
        target: Target::Primitive("detection.sensor.position"),
        meaning: "The station's latitude in degrees, from its GPS or typed in by its operator (the row does not say which, so position_source is unknown). WGS 84, as GPS gives it",
        specials: &[
            special(
                "0 with longitude 0",
                Means::Unknown,
                "KrakenSDR writes 0, 0 with no GPS fix or no location set: the position is unknown, never a point at 0, 0",
            ),
            special("beyond 90", Means::Rejected, "not a latitude"),
        ],
    },
    FieldRule {
        pointer: "/*/longitude",
        target: Target::Primitive("detection.sensor.position"),
        meaning: "The station's longitude in degrees",
        specials: &[special("beyond 180", Means::Rejected, "not a longitude")],
    },
    FieldRule {
        pointer: "/*/heading",
        target: Target::Primitive("detection.sensor.heading"),
        meaning: "Degrees from true north the array's front faces: the GPS course while moving, or the operator's fixed heading. A UCA row carries it as detection.sensor.heading; any other row keeps it in extensions",
        specials: &[
            special(
                "0",
                Means::Unknown,
                "KrakenSDR's starting heading, and its heading again when the GPS loses its fix: never read as north",
            ),
            special("360 or more, or below 0", Means::Rejected, "not a heading"),
        ],
    },
    FieldRule {
        pointer: "/*/gps_heading",
        target: Target::Passthrough,
        meaning: "The heading again, reserved by KrakenSDR to tell a GPS heading from a compass heading; the same value today",
        specials: &[],
    },
    FieldRule {
        pointer: "/*/location",
        target: Target::Framing,
        meaning: "The text GPS",
        specials: &[special("other", Means::Rejected, "the columns are not where the row format puts them")],
    },
    FieldRule {
        pointer: "/*/reserved/*",
        target: Target::Framing,
        meaning: "Four reserved columns, each the text R",
        specials: &[special("other", Means::Rejected, "the columns are not where the row format puts them")],
    },
    FieldRule {
        pointer: "/*/doa_spectrum",
        target: Target::Passthrough,
        meaning: "The DOA pseudo-spectrum, one value per scan angle in dB above its minimum, as written (comma and space between values)",
        specials: &[special("missing", Means::Absent, "no values after the reserved columns")],
    },
];

/// One row as written.
struct Row<'a> {
    /// The line, with its newline.
    raw: &'a [u8],
    /// Its columns, or why it is not text.
    columns: Result<Vec<&'a str>, Reason>,
}

/// The rows of a document, or why the document cannot be read as rows at all. Rows are cut at
/// each newline in the bytes, so a row that is not UTF-8 or not a row is quarantined alone.
fn rows(src: &[u8]) -> Result<Vec<Row<'_>>, Vec<Reason>> {
    let mut out = Vec::new();
    for raw in src.split_inclusive(|&b| b == b'\n') {
        let path = format!("/{}", out.len());
        let columns =
            std::str::from_utf8(raw).map_err(|e| reason(ReasonCode::BadFormat, &path, e.to_string())).map(|line| {
                // A blank line is a row of one empty column, quarantined alone like any row that is not one.
                let body = line.strip_suffix('\n').unwrap_or(line);
                // Columns are joined with ", " and the row ends with " \n".
                let body = body.strip_suffix(' ').unwrap_or(body);
                body.split(',')
                    .enumerate()
                    .map(|(i, c)| if i == 0 { c } else { c.strip_prefix(' ').unwrap_or(c) })
                    .collect()
            });
        out.push(Row { raw, columns });
    }
    if out.is_empty() {
        return Err(vec![reason(ReasonCode::BadFormat, "", "no rows")]);
    }
    Ok(out)
}

/// A finite number as a reader that holds every JSON number as a double writes it back: a
/// whole number as an integer (360.0 is 360), -0.0 as a float so its sign survives.
fn js_number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() <= pidgin_core::MAX_SAFE_INTEGER as f64 && !(v == 0.0 && v.is_sign_negative()) {
        Value::from(v as i64)
    } else {
        Value::from(v)
    }
}

/// A finite number, as written.
fn number(text: &str, path: &str) -> Result<f64, Reason> {
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| reason(ReasonCode::BadFormat, path, format!("{text:?} is not a number")))
}

/// An integer, as written.
fn integer(text: &str, path: &str) -> Result<i64, Reason> {
    text.parse::<i64>().map_err(|_| reason(ReasonCode::BadFormat, path, format!("{text:?} is not an integer")))
}

/// `v` as Python's `str` writes a float, as KrakenSDR's rows do: the shortest digits that read
/// back the same, `.0` on a whole number, and an exponent below 1e-4 and from 1e16.
fn py_float(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-4..1e16).contains(&a) {
        let s = format!("{v:e}");
        let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let exp: i32 = exp.parse().unwrap_or(0);
        return format!("{mantissa}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    if v.fract() == 0.0 { format!("{v:.1}") } else { format!("{v}") }
}

/// A frequency as written: whole hertz as an integer, as KrakenSDR's settings hold them.
fn hz_text(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 { format!("{v:.0}") } else { py_float(v) }
}

/// A row's primitives and extensions, or every reason it cannot be read.
fn record(i: usize, c: &[&str]) -> Result<Record, Vec<Reason>> {
    let p = |name: &str| format!("/{i}/{name}");
    if c.len() < COLUMNS.len() {
        return Err(vec![reason(
            ReasonCode::BadFormat,
            &format!("/{i}"),
            format!("{} columns; a row has at least {}", c.len(), COLUMNS.len()),
        )]);
    }
    let mut errs = Vec::new();
    for (k, want) in [(12, LOCATION), (13, RESERVED), (14, RESERVED), (15, RESERVED), (16, RESERVED)] {
        if c[k] != want {
            errs.push(reason(
                ReasonCode::BadFormat,
                &p(COLUMNS[k]),
                format!("{:?} where the row has {want:?}: a comma in the station ID, or not a Kraken App row", c[k]),
            ));
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let mut take = |r: Result<f64, Reason>| r.map_err(|e| errs.push(e)).ok();
    let doa = take(number(c[1], &p("doa")));
    let confidence = take(number(c[2], &p("confidence")));
    let power = take(number(c[3], &p("power")));
    let freq = take(number(c[4], &p("frequency")));
    let lat = take(number(c[8], &p("latitude")));
    let lon = take(number(c[9], &p("longitude")));
    let heading = take(number(c[10], &p("heading")));
    let gps_heading = take(number(c[11], &p("gps_heading")));
    let ms = integer(c[0], &p("timestamp")).and_then(|ms| {
        u64::try_from(ms).map_err(|_| reason(ReasonCode::OutOfRange, &p("timestamp"), "before the epoch"))
    });
    let ms = ms.map_err(|e| errs.push(e)).ok();
    let latency = integer(c[6], &p("latency")).map_err(|e| errs.push(e)).ok();
    let checks = [
        (freq.is_some_and(|f| f <= 0.0), 4, "not a frequency above 0 Hz"),
        (lat.is_some_and(|l| l.abs() > 90.0), 8, "beyond 90 degrees"),
        (lon.is_some_and(|l| l.abs() > 180.0), 9, "beyond 180 degrees"),
        (heading.is_some_and(|h| !(0.0..360.0).contains(&h)), 10, "not a heading from 0 up to 360"),
    ];
    for (bad, k, why) in checks {
        if bad {
            errs.push(reason(ReasonCode::OutOfRange, &p(COLUMNS[k]), format!("{:?} is {why}", c[k])));
        }
    }
    let (
        Some(ms),
        Some(doa),
        Some(confidence),
        Some(power),
        Some(freq),
        Some(latency),
        Some(lat),
        Some(lon),
        Some(heading),
        Some(gps_heading),
        true,
    ) = (ms, doa, confidence, power, freq, latency, lat, lon, heading, gps_heading, errs.is_empty())
    else {
        return Err(errs);
    };
    let station = c[7];
    let arrangement = c[5];
    let mut ext = BTreeMap::from([
        (p("confidence"), js_number(confidence)),
        (p("antenna_arrangement"), Value::from(arrangement)),
        (p("latency"), Value::from(latency)),
        (p("gps_heading"), js_number(gps_heading)),
    ]);
    let azimuth = doa.rem_euclid(360.0);
    if azimuth != doa {
        ext.insert(p("doa"), js_number(doa));
    }
    let heading = if arrangement == CIRCULAR {
        if heading == 0.0 {
            Tri::Unknown
        } else {
            Tri::Present(Course { value_deg: heading, reference: Tri::Present("true".into()) })
        }
    } else {
        ext.insert(p("heading"), js_number(heading));
        Tri::Absent
    };
    if c.len() > COLUMNS.len() {
        ext.insert(p("doa_spectrum"), Value::from(c[COLUMNS.len()..].join(", ")));
    }
    let position =
        if (lat, lon) == (0.0, 0.0) { Tri::Unknown } else { Tri::Present(Position { lat_deg: lat, lon_deg: lon }) };
    // The row does not say whether a position came from GPS or was typed in.
    let position_source = if matches!(position, Tri::Present(_)) { Tri::Unknown } else { Tri::Absent };
    let id = if station.is_empty() { Tri::Unknown } else { Tri::Present(station.to_owned()) };
    let name = if station.is_empty() { "unknown" } else { station };
    let detection = Detection {
        modality: Tri::Present("rf".into()),
        sensor: Tri::Present(Sensor { id, position, position_source, altitude: Tri::Absent, heading }),
        bearing: Tri::Present(Bearing {
            azimuth_deg: azimuth,
            reference: Tri::Present("sensor".into()),
            elevation_deg: Tri::Absent,
            error: Tri::Absent,
        }),
        range: Tri::Absent,
        signal: Tri::Present(Signal {
            center_freq_hz: Tri::Present(freq),
            bandwidth_hz: Tri::Absent,
            level: Tri::Present(Level { value_db: power, reference: Tri::Present("relative".into()) }),
        }),
        classes: Tri::Absent,
        classifier: Tri::Absent,
    };
    let observed_at = match ms {
        0 => Tri::Unknown,
        ms => Instant::new(ms / 1000, (ms % 1000) as u32 * 1_000_000).map_or(Tri::Unknown, Tri::Present),
    };
    Ok(Record {
        entity_id: format!("krakensdr:{name}:{}", hz_text(freq)),
        kind: "observation",
        native_id: hz_text(freq),
        observed_at,
        source_clock: Tri::Absent,
        valid_until: Tri::Absent,
        space: Tri::Absent,
        uncertainty: Tri::Absent,
        detection: Tri::Present(detection),
        derived: vec![],
        originator: Tri::Present(format!("krakensdr:{name}")),
        extensions: ext,
    })
}

impl Adapter for Krakensdr {
    fn id(&self) -> &'static str {
        "krakensdr"
    }
    fn content_type(&self) -> &'static str {
        "text/csv"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/krakensdr.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        Ok(rows(src)?
            .into_iter()
            .enumerate()
            .map(|(i, row)| match row.columns.map_err(|r| vec![r]).and_then(|c| record(i, &c)) {
                Ok(rec) => Decoded::Envelope(build::envelope(self, ctx, row.raw, i, rec)),
                Err(reasons) => Decoded::Quarantined { raw: row.raw.to_vec(), reasons },
            })
            .collect())
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let mut out = String::new();
        for (i, env) in envelopes.iter().enumerate() {
            out.push_str(&row(i, env)?);
        }
        Ok(out.into_bytes())
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let mut out = Vec::new();
        for (i, row) in rows(src)?.iter().enumerate() {
            // A row that is not text has no fields; it is quarantined whole.
            let Ok(columns) = &row.columns else { continue };
            for (k, text) in columns.iter().take(COLUMNS.len()).enumerate() {
                // Numbers compare by value, so 315 and 315.0 are the same bearing.
                let value = match k {
                    5 | 7 | 12..=16 => (*text).to_owned(),
                    _ => text.parse::<f64>().map_or_else(|_| (*text).to_owned(), py_float),
                };
                out.push((format!("/{i}/{}", COLUMNS[k]), value));
            }
            if columns.len() > COLUMNS.len() {
                out.push((format!("/{i}/doa_spectrum"), columns[COLUMNS.len()..].join(", ")));
            }
        }
        Ok(out)
    }
}

/// Row `i` rebuilt from its envelope alone.
fn row(i: usize, env: &Envelope) -> Result<String, Vec<Reason>> {
    let p = |name: &str| format!("/{i}/{name}");
    let missing = |path: &str| vec![reason(ReasonCode::MissingRequired, path, "needed to rebuild the row")];
    let ext = |name: &str| build::ext(env, &p(name)).ok_or_else(|| missing(&p(name)));
    let num = |name: &str| ext(name)?.as_f64().ok_or_else(|| missing(&p(name)));
    let Tri::Present(d) = &env.detection else { return Err(missing("/detection")) };
    let (Tri::Present(s), Tri::Present(b), Tri::Present(sig)) = (&d.sensor, &d.bearing, &d.signal) else {
        return Err(missing("/detection"));
    };
    let ms = match env.time.observed_at {
        Tri::Present(t) if t.ns % 1_000_000 == 0 => t.total_ns() / 1_000_000,
        Tri::Present(_) => {
            return Err(vec![reason(ReasonCode::OutOfRange, "/time/observed_at", "a whole millisecond")]);
        }
        Tri::Unknown | Tri::Absent => 0,
    };
    let doa = match build::ext(env, &p("doa")) {
        Some(v) => v.as_f64().ok_or_else(|| missing(&p("doa")))?,
        None => b.azimuth_deg,
    };
    let (&Tri::Present(freq), Tri::Present(level)) = (&sig.center_freq_hz, &sig.level) else {
        return Err(missing("/detection/signal"));
    };
    let station = match &s.id {
        Tri::Present(id) => id.as_str(),
        Tri::Unknown | Tri::Absent => "",
    };
    let (lat, lon) = match &s.position {
        Tri::Present(pos) => (pos.lat_deg, pos.lon_deg),
        Tri::Unknown | Tri::Absent => (0.0, 0.0),
    };
    let heading = match &s.heading {
        Tri::Present(h) => h.value_deg,
        Tri::Unknown => 0.0,
        Tri::Absent => num("heading")?,
    };
    let latency = ext("latency")?.as_i64().ok_or_else(|| missing(&p("latency")))?;
    let arrangement = ext("antenna_arrangement")?.as_str().ok_or_else(|| missing(&p("antenna_arrangement")))?;
    let mut columns = vec![
        ms.to_string(),
        py_float(doa),
        py_float(num("confidence")?),
        py_float(level.value_db),
        hz_text(freq),
        arrangement.to_owned(),
        latency.to_string(),
        station.to_owned(),
        py_float(lat),
        py_float(lon),
        py_float(heading),
        py_float(num("gps_heading")?),
        LOCATION.to_owned(),
    ];
    columns.extend([RESERVED; 4].map(str::to_owned));
    if let Some(spectrum) = build::ext(env, &p("doa_spectrum")) {
        columns.push(spectrum.as_str().ok_or_else(|| missing(&p("doa_spectrum")))?.to_owned());
    }
    Ok(format!("{} \n", columns.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_are_written_as_python_writes_them() {
        for (v, text) in [
            (315.0, "315.0"),
            (0.0, "0.0"),
            (-41.5, "-41.5"),
            (0.1, "0.1"),
            (1e-5, "1e-05"),
            (1.5e16, "1.5e+16"),
            (30.123456789, "30.123456789"),
        ] {
            assert_eq!(py_float(v), text);
        }
    }
}
