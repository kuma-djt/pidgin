//! Cursor on Target (CoT): one `<event>` XML document per source unit, optionally after an
//! XML declaration.
//!
//! Fields follow the public MITRE CoT base-event and track schemas. The XML is read by a
//! small, strict reader written for this subset: no DTDs, no entities beyond the five
//! predefined ones and character references, no processing instructions other than the
//! leading XML declaration. Anything else is quarantined with a reason.
//!
//! The encoder writes the canonical form ATAK-CIV's `CotEvent.buildXml` writes: attributes
//! in single quotes in a fixed order, `<point .../>` then `<detail>`, no white space between
//! elements. `<detail>` is carried as written. A document in any other layout round-trips
//! with its data intact and the layout differences named.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::build::{self, Record, reason};
use crate::fields::{self, FieldRule, Means, Target, special};
use crate::time::{format_rfc3339_utc, parse_rfc3339_utc, rfc3339_fraction_digits};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Cot;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "MITRE, Cursor-on-Target Message Router User's Guide (CoT base schema, Table 2-1)",
        url: "https://www.mitre.org/sites/default/files/pdf/09_4937.pdf",
    },
    PublicSpec {
        title: "MITRE, CoT Base-Event Schema (public release), as published in the ATAK-CIV repository",
        url: "https://github.com/deptofdefense/AndroidTacticalAssaultKit-CIV/blob/main/takcot/mitre/CoT%20Base-Event%20Schema%20%20(PUBLIC%20RELEASE).xsd",
    },
    PublicSpec {
        title: "MITRE, CoT Track Schema (public release), as published in the ATAK-CIV repository",
        url: "https://github.com/deptofdefense/AndroidTacticalAssaultKit-CIV/blob/main/takcot/mitre/CoT%20Track%20Schema%20%20(PUBLIC%20RELEASE).xsd",
    },
    PublicSpec {
        title: "ATAK-CIV CotPoint.java: 9999999 marks an unknown hae, ce or le",
        url: "https://github.com/deptofdefense/AndroidTacticalAssaultKit-CIV/blob/main/atak/ATAK/app/src/main/java/com/atakmap/coremap/cot/event/CotPoint.java",
    },
    PublicSpec {
        title: "ATAK-CIV CotEvent.java: buildXml, the layout this adapter writes",
        url: "https://github.com/deptofdefense/AndroidTacticalAssaultKit-CIV/blob/main/atak/ATAK/app/src/main/java/com/atakmap/coremap/cot/event/CotEvent.java",
    },
];

/// ATAK-CIV `CotPoint.UNKNOWN`: an unknown hae, ce or le.
pub(crate) const UNKNOWN: f64 = 9_999_999.0;
/// Largest source unit read. Base64 in the envelope must stay under the core's 1 MiB limit.
const MAX_UNIT: usize = 256 * 1024;
/// Deepest element nesting read inside `<detail>`.
const MAX_DEPTH: usize = 32;
/// Longest number text read, and the most fraction digits written back.
const MAX_NUMBER: usize = 40;

/// Event attributes in the order the encoder writes them (ATAK-CIV `CotEvent.buildXml`).
const EVENT_ATTRS: &[&str] = &["version", "uid", "type", "time", "start", "stale", "how", "opex", "qos", "access"];
const POINT_ATTRS: &[&str] = &["lat", "lon", "hae", "ce", "le"];

const SENTINEL_NOTE: &str = "Any decimal equal to 9999999 (ATAK writes 9999999.0): ATAK-CIV CotPoint.UNKNOWN";

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/xml_decl",
        target: Target::Passthrough,
        meaning: "XML declaration, carried as written: version 1.0, then optional encoding (UTF-8 only) and standalone",
        specials: &[
            special("missing", Means::Absent, "No declaration; the extension is omitted and none is written back"),
            special(
                "other",
                Means::Rejected,
                "An XML version other than 1.0, an encoding other than UTF-8, or a malformed declaration",
            ),
        ],
    },
    FieldRule {
        pointer: "/layout/prolog",
        target: Target::Framing,
        meaning: "White space between the declaration and <event>. The canonical form writes none",
        specials: &[special(
            "other",
            Means::Rejected,
            "A DTD, comment or processing instruction before <event>. DTDs can declare entities; comments are only carried inside <detail>",
        )],
    },
    FieldRule {
        pointer: "/layout/event_tag",
        target: Target::Framing,
        meaning: "The <event> start tag as written: attribute order, quotes, spacing and character references. Rebuilt with version, uid, type, time, start, stale, how, opex, qos, access in single quotes (ATAK-CIV CotEvent.buildXml)",
        specials: &[special(
            "other",
            Means::Rejected,
            "An attribute the base schema does not define, a duplicate attribute, or a literal tab or line break in a value (XML would turn it into a space; write a character reference)",
        )],
    },
    FieldRule {
        pointer: "/layout/point_tag",
        target: Target::Framing,
        meaning: "The <point> element as written. Rebuilt as <point lat='' lon='' hae='' ce='' le='' />",
        specials: &[special("other", Means::Rejected, "An attribute other than the five, or content inside <point>")],
    },
    FieldRule {
        pointer: "/layout/content",
        target: Target::Framing,
        meaning: "Order of <point> and <detail> inside <event> and the white space around them. The base schema allows either order (xs:all); the canonical form writes point then detail with no white space",
        specials: &[special(
            "other",
            Means::Rejected,
            "Text, a comment or an element other than point and detail directly inside <event>, or either one twice",
        )],
    },
    FieldRule {
        pointer: "/layout/end_tag",
        target: Target::Framing,
        meaning: "The </event> end tag as written",
        specials: &[],
    },
    FieldRule {
        pointer: "/layout/epilog",
        target: Target::Framing,
        meaning: "White space after </event>. The canonical form writes none",
        specials: &[special("other", Means::Rejected, "Anything but white space after </event>")],
    },
    FieldRule {
        pointer: "/event/@version",
        target: Target::Passthrough,
        meaning: "Schema version, a decimal of 2 or more (2.0 in the MITRE guide), carried as written",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special("other", Means::Rejected, "Not a decimal, or below 2"),
        ],
    },
    FieldRule {
        pointer: "/event/@uid",
        target: Target::Primitive("identity.native_id"),
        meaning: "Globally unique name for this piece of information; entity ID is cot:<uid>. It names the information, not who sent it (the MITRE guide's example uid J-01334 is on a hostile aircraft), and the base schema has no sender field, so provenance.originator is unknown",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special("empty", Means::Rejected, "An empty uid names nothing"),
        ],
    },
    FieldRule {
        pointer: "/event/@type",
        target: Target::Passthrough,
        meaning: "Hierarchical type such as a-f-G-U-C, carried as written. identity.kind comes from its first component: a (atoms, an actual thing) is track, b (bits, meta information about sensor data) is observation, anything else (reservations, tasking, capability, mapping, other community types) is message",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special(
                "other",
                Means::Rejected,
                "Not the base schema pattern \\w+(-\\w+)*(;[^;]*)?, with \\w read as ASCII letters, digits and _",
            ),
        ],
    },
    FieldRule {
        pointer: "/event/@time",
        target: Target::Primitive("time.observed_at"),
        meaning: "When the event was generated: the event's birth time stamp, UTC. CoT carries no separate observation time; Pidgin reads the generation time as observed_at, so data age is the age since the event was generated",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special(
                "other",
                Means::Rejected,
                "Not YYYY-MM-DDThh:mm:ss[.f]Z in UTC, before 1970, or more than 9 fraction digits (finer than the envelope's nanoseconds)",
            ),
        ],
    },
    FieldRule {
        pointer: "/event/@time/digits",
        target: Target::Passthrough,
        meaning: "Number of fraction-of-second digits time was written with, 0 to 9: the precision the source chose (the base schema allows any number). The encoder writes this many",
        specials: &[],
    },
    FieldRule {
        pointer: "/event/@start",
        target: Target::Passthrough,
        meaning: "Start of the event's validity interval, UTC, carried as written. The envelope has no valid-from primitive",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special("other", Means::Rejected, "Not a UTC time, as for time"),
        ],
    },
    FieldRule {
        pointer: "/event/@stale",
        target: Target::Primitive("time.valid_until"),
        meaning: "End of the event's validity interval, UTC",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special("other", Means::Rejected, "Not a UTC time, as for time"),
            special(
                "before start",
                Means::Rejected,
                "start and stale define an interval; stale before start inverts it. stale before time but not before start is carried",
            ),
        ],
    },
    FieldRule {
        pointer: "/event/@stale/digits",
        target: Target::Passthrough,
        meaning: "Number of fraction-of-second digits stale was written with, 0 to 9. The encoder writes this many",
        specials: &[],
    },
    FieldRule {
        pointer: "/event/@how",
        target: Target::Passthrough,
        meaning: "How the coordinates were generated, such as m-g (machine, GPS) or h-e (human, estimated), carried as written",
        specials: &[
            special(
                "missing",
                Means::Absent,
                "Required by the base schema, but the MITRE guide's own example event has none; carried as absent, never defaulted",
            ),
            special("other", Means::Rejected, "Not the base schema pattern \\w(-\\w+)*"),
        ],
    },
    FieldRule {
        pointer: "/event/@opex",
        target: Target::Passthrough,
        meaning: "Operation, exercise or simulation: o, e or s, optionally followed by -<name>, carried as written",
        specials: &[
            special("missing", Means::Absent, "The schema's \"no statement\"; the extension is omitted"),
            special("empty", Means::Value, "Carried as an empty string"),
        ],
    },
    FieldRule {
        pointer: "/event/@qos",
        target: Target::Passthrough,
        meaning: "Quality of service, priority-overtaking-assurance such as 1-r-c, carried as written",
        specials: &[
            special("missing", Means::Absent, "Optional; the extension is omitted"),
            special("other", Means::Rejected, "Not the base schema pattern \\d-\\w-\\w"),
        ],
    },
    FieldRule {
        pointer: "/event/@access",
        target: Target::Passthrough,
        meaning: "Who has access to the event, free text, carried as written. Not the releasability marking: the ingest context supplies that",
        specials: &[
            special("missing", Means::Absent, "Optional; the extension is omitted"),
            special("empty", Means::Value, "Carried as an empty string"),
        ],
    },
    FieldRule {
        pointer: "/event/point/@lat",
        target: Target::Primitive("space.position"),
        meaning: "Latitude, WGS 84, signed decimal degrees",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special(
                "other",
                Means::Rejected,
                "Not a decimal, outside -90 to 90, or more digits than a 64-bit float holds at the written precision",
            ),
        ],
    },
    FieldRule {
        pointer: "/event/point/@lat/digits",
        target: Target::Passthrough,
        meaning: "Number of fraction digits lat was written with. The encoder writes this many, so 45.50 comes back as 45.50",
        specials: &[],
    },
    FieldRule {
        pointer: "/event/point/@lon",
        target: Target::Primitive("space.position"),
        meaning: "Longitude, WGS 84, signed decimal degrees",
        specials: &[
            special("missing", Means::Rejected, "Required by the base schema"),
            special(
                "other",
                Means::Rejected,
                "Not a decimal, outside -180 to 180, or more digits than a 64-bit float holds at the written precision",
            ),
        ],
    },
    FieldRule {
        pointer: "/event/point/@lon/digits",
        target: Target::Passthrough,
        meaning: "Number of fraction digits lon was written with",
        specials: &[],
    },
    FieldRule {
        pointer: "/event/point/@hae",
        target: Target::Primitive("space.altitude"),
        meaning: "Height above the WGS 84 ellipsoid, metres: altitude with reference HAE",
        specials: &[
            special("9999999", Means::Unknown, SENTINEL_NOTE),
            special("missing", Means::Rejected, "Required by the base schema"),
            special("other", Means::Rejected, "Not a decimal, or more digits than a 64-bit float holds"),
        ],
    },
    FieldRule {
        pointer: "/event/point/@hae/digits",
        target: Target::Passthrough,
        meaning: "Number of fraction digits hae was written with, kept for the unknown value too",
        specials: &[],
    },
    FieldRule {
        pointer: "/event/point/@ce",
        target: Target::Passthrough,
        meaning: "Circular error, metres, carried as written. Not uncertainty.cep_m: the base schema makes it a one-sigma radius when it is an error at all (it may just bound an area), and ATAK-CIV calls it CE90. Neither is a CEP (50%)",
        specials: &[
            special("9999999", Means::Unknown, SENTINEL_NOTE),
            special("missing", Means::Rejected, "Required by the base schema"),
            special("other", Means::Rejected, "Not a decimal"),
        ],
    },
    FieldRule {
        pointer: "/event/point/@le",
        target: Target::Passthrough,
        meaning: "Linear error about hae, metres, one sigma when it is an error at all, carried as written. The envelope has no vertical error primitive",
        specials: &[
            special("9999999", Means::Unknown, SENTINEL_NOTE),
            special("missing", Means::Rejected, "Required by the base schema"),
            special("other", Means::Rejected, "Not a decimal"),
        ],
    },
    FieldRule {
        pointer: "/event/detail",
        target: Target::Passthrough,
        meaning: "The whole <detail> element as written (attributes, children, comments, CDATA), with the values of track@course and track@speed cut out: they travel as space.course and space.speed and the encoder puts them back. Well-formed XML only, at most 32 levels deep, no processing instructions, no entities beyond the five predefined and character references",
        specials: &[
            special("missing", Means::Absent, "detail is optional; the extension is omitted"),
            special(
                "two tracks",
                Means::Rejected,
                "More than one <track> directly inside <detail>: which velocity applies is ambiguous",
            ),
        ],
    },
    FieldRule {
        pointer: "/event/detail/track/@course",
        target: Target::Primitive("space.course"),
        meaning: "Direction of motion, decimal degrees from true north, 0 to under 360 (CoT track schema)",
        specials: &[
            special(
                "missing",
                Means::Rejected,
                "Required by the track schema when <track> is there. With no <track>, course is absent",
            ),
            special("other", Means::Rejected, "Not a decimal, or outside 0 to under 360"),
        ],
    },
    FieldRule {
        pointer: "/event/detail/track/@course/digits",
        target: Target::Passthrough,
        meaning: "Number of fraction digits course was written with",
        specials: &[],
    },
    FieldRule {
        pointer: "/event/detail/track/@speed",
        target: Target::Primitive("space.speed"),
        meaning: "Speed, metres per second, 0 or more. The track schema defines it as the magnitude of the 3-D velocity and notes many systems send only the horizontal part; the envelope's speed_mps does not say which",
        specials: &[
            special(
                "missing",
                Means::Rejected,
                "Required by the track schema when <track> is there. With no <track>, speed is absent",
            ),
            special("other", Means::Rejected, "Not a decimal, or below 0"),
        ],
    },
    FieldRule {
        pointer: "/event/detail/track/@speed/digits",
        target: Target::Passthrough,
        meaning: "Number of fraction digits speed was written with",
        specials: &[],
    },
];

fn bad(path: &str, detail: impl Into<String>) -> Reason {
    reason(ReasonCode::BadFormat, path, detail)
}

// ---------------------------------------------------------------------------------------
// A strict reader for the XML subset CoT uses.
// ---------------------------------------------------------------------------------------

/// One attribute: its decoded value and where its raw value text sits in the input.
#[derive(Debug, Clone)]
struct Attr {
    name: String,
    value: String,
    raw: (usize, usize),
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b':' || c >= 0x80
}

fn is_name_char(c: u8) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == b'-' || c == b'.'
}

/// The characters XML 1.0 allows in a document.
fn xml_char(c: char) -> bool {
    matches!(c as u32, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Replace the five predefined entities and character references. Anything else that starts
/// with `&` is quarantined: without a DTD no other entity exists, and DTDs are refused.
fn decode_refs(raw: &[u8], path: &str) -> Result<String, Reason> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while let Some(&c) = raw.get(i) {
        if c != b'&' {
            out.push(c);
            i += 1;
            continue;
        }
        let rest = raw.get(i + 1..).unwrap_or_default();
        let Some(len) = rest.iter().take(12).position(|&c| c == b';') else {
            return Err(bad(path, "& must start an entity or character reference ending in ;"));
        };
        let name = &rest[..len];
        let ch = match name {
            b"lt" => '<',
            b"gt" => '>',
            b"amp" => '&',
            b"quot" => '"',
            b"apos" => '\'',
            [b'#', b'x', hex @ ..] if !hex.is_empty() && hex.iter().all(u8::is_ascii_hexdigit) => {
                char_ref(u32::from_str_radix(&text(hex), 16).ok(), path)?
            }
            [b'#', dec @ ..] if !dec.is_empty() && dec.iter().all(u8::is_ascii_digit) => {
                char_ref(text(dec).parse().ok(), path)?
            }
            _ => {
                return Err(reason(
                    ReasonCode::NotAllowedValue,
                    path,
                    format!(
                        "&{}; is not one of the five predefined entities or a character reference; other entities need a DTD, and DTDs are refused",
                        text(name)
                    ),
                ));
            }
        };
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        i += len + 2;
    }
    String::from_utf8(out).map_err(|_| bad(path, "not UTF-8"))
}

fn char_ref(n: Option<u32>, path: &str) -> Result<char, Reason> {
    n.and_then(char::from_u32)
        .filter(|&c| xml_char(c))
        .ok_or_else(|| bad(path, "character reference to a character XML does not allow"))
}

struct Scan<'a> {
    b: &'a [u8],
    i: usize,
}

impl Scan<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn starts(&self, s: &str) -> bool {
        self.b.get(self.i..).is_some_and(|r| r.starts_with(s.as_bytes()))
    }

    /// Skip white space; how many bytes were skipped.
    fn ws(&mut self) -> usize {
        let start = self.i;
        while self.peek().is_some_and(is_ws) {
            self.i += 1;
        }
        self.i - start
    }

    /// Position of `pat` at or after `from`.
    fn find(&self, from: usize, pat: &str) -> Option<usize> {
        let hay = self.b.get(from..)?;
        hay.windows(pat.len()).position(|w| w == pat.as_bytes()).map(|k| from + k)
    }

    fn expect(&mut self, c: u8, path: &str, what: &str) -> Result<(), Reason> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(bad(path, format!("expected {what}")))
        }
    }

    fn name(&mut self, path: &str) -> Result<String, Reason> {
        let start = self.i;
        if !self.peek().is_some_and(is_name_start) {
            return Err(bad(path, "expected an element or attribute name"));
        }
        while self.peek().is_some_and(is_name_char) {
            self.i += 1;
        }
        Ok(text(&self.b[start..self.i]))
    }

    /// Attributes up to `>` or `/>`, which is consumed. Returns the attributes and whether
    /// the element closed itself.
    fn attrs(&mut self, path: &str) -> Result<(Vec<Attr>, bool), Reason> {
        let mut out: Vec<Attr> = Vec::new();
        loop {
            let spaced = self.ws() > 0;
            match self.peek() {
                Some(b'>') => {
                    self.i += 1;
                    return Ok((out, false));
                }
                Some(b'/') if self.starts("/>") => {
                    self.i += 2;
                    return Ok((out, true));
                }
                None => return Err(bad(path, "the input ends inside a tag")),
                _ if !spaced => return Err(bad(path, "attributes are separated by white space")),
                _ => {}
            }
            let name = self.name(path)?;
            let p = format!("{path}/@{name}");
            self.ws();
            self.expect(b'=', &p, "= after the attribute name")?;
            self.ws();
            let q = match self.peek() {
                Some(q @ (b'"' | b'\'')) => q,
                _ => return Err(bad(&p, "attribute values are quoted")),
            };
            let start = self.i + 1;
            let len = self.b.get(start..).unwrap_or_default().iter().position(|&c| c == q);
            let Some(len) = len else { return Err(bad(&p, "unterminated attribute value")) };
            let raw = &self.b[start..start + len];
            if raw.contains(&b'<') {
                return Err(bad(&p, "< is not allowed in an attribute value"));
            }
            if raw.iter().any(|c| matches!(c, b'\t' | b'\n' | b'\r')) {
                return Err(bad(
                    &p,
                    "a literal tab or line break in an attribute value; XML turns it into a space, so write a character reference",
                ));
            }
            let value = decode_refs(raw, &p)?;
            if out.iter().any(|a| a.name == name) {
                return Err(reason(ReasonCode::Duplicate, &p, "attribute given twice"));
            }
            out.push(Attr { name, value, raw: (start, start + len) });
            self.i = start + len + 1;
        }
    }
}

/// What a scan of one `<detail>` element found.
struct DetailScan {
    /// Index just past the element.
    end: usize,
    /// Each `<track>` directly inside `<detail>`: its course and speed attributes.
    tracks: Vec<(Option<Attr>, Option<Attr>)>,
}

/// Scan the `<detail>` element starting at `start` (at its `<`). Checks it is well-formed
/// and finds the `<track>` elements directly inside it.
fn scan_detail(b: &[u8], start: usize) -> Result<DetailScan, Reason> {
    const P: &str = "/event/detail";
    let mut s = Scan { b, i: start };
    s.expect(b'<', P, "<detail")?;
    if s.name(P)? != "detail" {
        return Err(bad(P, "expected <detail>"));
    }
    let (_, closed) = s.attrs(P)?;
    let mut tracks = Vec::new();
    if closed {
        return Ok(DetailScan { end: s.i, tracks });
    }
    let mut stack = vec!["detail".to_owned()];
    while !stack.is_empty() {
        match s.peek() {
            None => return Err(bad(P, "an element inside <event> is not closed")),
            Some(b'<') if s.starts("</") => {
                s.i += 2;
                let name = s.name(P)?;
                s.ws();
                s.expect(b'>', P, "> after an end tag name")?;
                if stack.pop().as_deref() != Some(name.as_str()) {
                    return Err(bad(P, format!("</{name}> does not close the open element")));
                }
            }
            Some(b'<') if s.starts("<!--") => {
                let end = s.find(s.i + 4, "--").ok_or_else(|| bad(P, "unterminated comment"))?;
                if b.get(end + 2) != Some(&b'>') {
                    return Err(bad(P, "-- is not allowed inside a comment"));
                }
                s.i = end + 3;
            }
            Some(b'<') if s.starts("<![CDATA[") => {
                s.i = s.find(s.i + 9, "]]>").ok_or_else(|| bad(P, "unterminated CDATA section"))? + 3;
            }
            Some(b'<') if s.starts("<!") => {
                return Err(reason(ReasonCode::NotAllowedValue, P, "DTD declarations are refused"));
            }
            Some(b'<') if s.starts("<?") => {
                return Err(reason(ReasonCode::NotAllowedValue, P, "processing instructions are refused"));
            }
            Some(b'<') => {
                s.i += 1;
                let name = s.name(P)?;
                let (attrs, closed) = s.attrs(&format!("{P}/{name}"))?;
                if stack.len() == 1 && name == "track" {
                    let find = |n: &str| attrs.iter().find(|a| a.name == n).cloned();
                    tracks.push((find("course"), find("speed")));
                }
                if !closed {
                    if stack.len() >= MAX_DEPTH {
                        return Err(reason(
                            ReasonCode::OutOfRange,
                            P,
                            format!("more than {MAX_DEPTH} levels of elements"),
                        ));
                    }
                    stack.push(name);
                }
            }
            Some(_) => {
                let end = b.get(s.i..).unwrap_or_default().iter().position(|&c| c == b'<').map_or(b.len(), |k| s.i + k);
                let chunk = &b[s.i..end];
                if chunk.windows(3).any(|w| w == b"]]>") {
                    return Err(bad(P, "]]> is not allowed in text"));
                }
                decode_refs(chunk, P)?;
                s.i = end;
            }
        }
    }
    Ok(DetailScan { end: s.i, tracks })
}

/// One element of a parsed CoT event: what other targets (Ditto) read it as.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Element {
    pub name: String,
    /// Attributes in document order, values with references replaced.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// Character data directly inside, CDATA included, references replaced; comments left out.
    pub text: String,
}

/// The `<event>` element of an event this crate wrote (or any well-formed event under the
/// same limits as the decoder: no DTD, nesting at most `MAX_DEPTH` deep).
pub(crate) fn tree(b: &[u8]) -> Result<Element, Reason> {
    let mut s = Scan { b, i: 0 };
    let skip_misc = |s: &mut Scan<'_>| -> Result<(), Reason> {
        loop {
            s.ws();
            let close = if s.starts("<?") {
                "?>"
            } else if s.starts("<!--") {
                "-->"
            } else {
                return Ok(());
            };
            s.i = s.find(s.i + 2, close).ok_or_else(|| bad("", "unterminated declaration or comment"))? + close.len();
        }
    };
    skip_misc(&mut s)?;
    let root = element(&mut s, "", 1)?;
    skip_misc(&mut s)?;
    if s.i != b.len() {
        return Err(bad("", "content after the root element"));
    }
    Ok(root)
}

fn element(s: &mut Scan<'_>, parent: &str, depth: usize) -> Result<Element, Reason> {
    s.expect(b'<', parent, "an element")?;
    let name = s.name(parent)?;
    let path = format!("{parent}/{name}");
    let (attrs, closed) = s.attrs(&path)?;
    let mut el = Element {
        name,
        attrs: attrs.into_iter().map(|a| (a.name, a.value)).collect(),
        children: Vec::new(),
        text: String::new(),
    };
    if closed {
        return Ok(el);
    }
    loop {
        match s.peek() {
            None => return Err(bad(&path, "the element is not closed")),
            Some(b'<') if s.starts("</") => {
                s.i += 2;
                let end = s.name(&path)?;
                s.ws();
                s.expect(b'>', &path, "> after an end tag name")?;
                if end != el.name {
                    return Err(bad(&path, format!("</{end}> does not close <{}>", el.name)));
                }
                return Ok(el);
            }
            Some(b'<') if s.starts("<!--") => {
                s.i = s.find(s.i + 4, "-->").ok_or_else(|| bad(&path, "unterminated comment"))? + 3;
            }
            Some(b'<') if s.starts("<![CDATA[") => {
                let end = s.find(s.i + 9, "]]>").ok_or_else(|| bad(&path, "unterminated CDATA section"))?;
                el.text.push_str(&text(&s.b[s.i + 9..end]));
                s.i = end + 3;
            }
            Some(b'<') if s.starts("<!") || s.starts("<?") => {
                return Err(reason(ReasonCode::NotAllowedValue, &path, "DTDs and processing instructions are refused"));
            }
            Some(b'<') => {
                if depth >= MAX_DEPTH {
                    return Err(reason(
                        ReasonCode::OutOfRange,
                        &path,
                        format!("more than {MAX_DEPTH} levels of elements"),
                    ));
                }
                el.children.push(element(s, &path, depth + 1)?);
            }
            Some(_) => {
                let end = s.b[s.i..].iter().position(|&c| c == b'<').map_or(s.b.len(), |k| s.i + k);
                el.text.push_str(&decode_refs(&s.b[s.i..end], &path)?);
                s.i = end;
            }
        }
    }
}

/// `<detail>` as carried: the element text with track@course and track@speed values cut out.
#[derive(Debug, Clone)]
struct Detail {
    text: String,
    /// `Some` when a `<track>` sits directly inside: its course and speed value text.
    track: Option<(Option<String>, Option<String>)>,
}

/// One parsed event document.
#[derive(Debug, Clone)]
struct Doc {
    decl: Option<String>,
    prolog: String,
    event_tag: String,
    event: Vec<Attr>,
    point_tag: String,
    point: Vec<Attr>,
    detail: Option<Detail>,
    content: Vec<String>,
    end_tag: String,
    epilog: String,
}

impl Doc {
    fn event_attr(&self, name: &str) -> Option<&str> {
        self.event.iter().find(|a| a.name == name).map(|a| a.value.as_str())
    }
    fn point_attr(&self, name: &str) -> Option<&str> {
        self.point.iter().find(|a| a.name == name).map(|a| a.value.as_str())
    }
}

/// The XML declaration at the start of `b`, if there is one: its text and its length.
fn xml_decl(b: &[u8]) -> Result<Option<String>, Reason> {
    const P: &str = "/xml_decl";
    if !(b.starts_with(b"<?xml") && b.get(5).is_some_and(|&c| is_ws(c))) {
        return Ok(None);
    }
    let s = Scan { b, i: 0 };
    let end = s.find(5, "?>").ok_or_else(|| bad(P, "unterminated XML declaration"))?;
    let mut inner = b[5..end].to_vec();
    inner.push(b'>');
    let (attrs, _) = Scan { b: &inner, i: 0 }.attrs(P)?;
    let names: Vec<&str> = attrs.iter().map(|a| a.name.as_str()).collect();
    let order_ok = matches!(
        names[..],
        ["version"] | ["version", "encoding"] | ["version", "standalone"] | ["version", "encoding", "standalone"]
    );
    if !order_ok {
        return Err(bad(P, "the declaration holds version, then optionally encoding and standalone"));
    }
    for a in &attrs {
        let ok = match a.name.as_str() {
            "version" => a.value == "1.0",
            "encoding" => a.value.eq_ignore_ascii_case("UTF-8"),
            _ => matches!(a.value.as_str(), "yes" | "no"),
        };
        if !ok {
            return Err(reason(
                ReasonCode::NotAllowedValue,
                &format!("{P}/{}", a.name),
                format!("{:?} is not supported (XML 1.0 in UTF-8 only)", a.value),
            ));
        }
    }
    Ok(Some(text(&b[..end + 2])))
}

fn refuse_markup(s: &Scan<'_>, path: &str, here: &str) -> Result<(), Reason> {
    let refuse = |d: String| Err(reason(ReasonCode::NotAllowedValue, path, d));
    if s.starts("<!DOCTYPE") || (s.starts("<!") && !s.starts("<!--")) {
        refuse("DTDs are refused: they can declare entities".into())
    } else if s.starts("<!--") {
        refuse(format!("comments are only carried inside <detail>, not {here}"))
    } else if s.starts("<?") {
        refuse("processing instructions other than the leading XML declaration are refused".into())
    } else {
        Ok(())
    }
}

fn parse(src: &[u8]) -> Result<Doc, Reason> {
    if src.len() > MAX_UNIT {
        return Err(reason(ReasonCode::TooLarge, "", format!("a CoT event is at most {MAX_UNIT} bytes")));
    }
    let doc = std::str::from_utf8(src).map_err(|e| bad("", format!("not UTF-8: {e}")))?;
    if doc.starts_with('\u{feff}') {
        return Err(bad("", "a byte order mark is not supported"));
    }
    if let Some(c) = doc.chars().find(|&c| !xml_char(c)) {
        return Err(bad("", format!("character U+{:04X} is not allowed in XML", c as u32)));
    }
    let decl = xml_decl(src)?;
    let mut s = Scan { b: src, i: decl.as_ref().map_or(0, String::len) };
    let prolog_start = s.i;
    s.ws();
    let prolog = text(&src[prolog_start..s.i]);
    refuse_markup(&s, "/layout/prolog", "before <event>")?;

    let event_start = s.i;
    if s.peek() != Some(b'<') {
        return Err(bad("/event", "expected <event>"));
    }
    s.i += 1;
    let root = s.name("/event")?;
    if root != "event" {
        return Err(reason(
            ReasonCode::NotAllowedValue,
            "/event",
            format!("the root element is <{root}>, not <event>"),
        ));
    }
    let (event, closed) = s.attrs("/event")?;
    if let Some(a) = event.iter().find(|a| !EVENT_ATTRS.contains(&a.name.as_str())) {
        return Err(reason(
            ReasonCode::UnknownField,
            &format!("/event/@{}", a.name),
            "the base schema does not define this event attribute",
        ));
    }
    let event_tag = text(&src[event_start..s.i]);
    if closed {
        return Err(reason(ReasonCode::MissingRequired, "/event/point", "an event needs a <point>"));
    }

    let mut point: Option<(String, Vec<Attr>)> = None;
    let mut detail: Option<Detail> = None;
    let mut content = Vec::new();
    let end_tag = loop {
        let ws_start = s.i;
        if s.ws() > 0 {
            content.push(format!("{:?}", text(&src[ws_start..s.i])));
        }
        refuse_markup(&s, "/layout/content", "directly inside <event>")?;
        match s.peek() {
            None => return Err(bad("/event", "<event> is not closed")),
            Some(b'<') if s.starts("</") => {
                let start = s.i;
                s.i += 2;
                let name = s.name("/event")?;
                s.ws();
                s.expect(b'>', "/event", "> after </event")?;
                if name != "event" {
                    return Err(bad("/event", format!("</{name}> does not close <event>")));
                }
                break text(&src[start..s.i]);
            }
            Some(b'<') => {
                let start = s.i;
                let mut look = Scan { b: src, i: start + 1 };
                let name = look.name("/event")?;
                match name.as_str() {
                    "point" if point.is_some() => {
                        return Err(reason(ReasonCode::Duplicate, "/event/point", "<point> given twice"));
                    }
                    "point" => {
                        let (attrs, closed) = look.attrs("/event/point")?;
                        if !closed {
                            look.expect(
                                b'<',
                                "/event/point",
                                "</point> right after <point ...>: point has no content",
                            )?;
                            look.expect(b'/', "/event/point", "</point>: point has no content")?;
                            if look.name("/event/point")? != "point" {
                                return Err(bad("/event/point", "expected </point>"));
                            }
                            look.ws();
                            look.expect(b'>', "/event/point", "> after </point")?;
                        }
                        if let Some(a) = attrs.iter().find(|a| !POINT_ATTRS.contains(&a.name.as_str())) {
                            return Err(reason(
                                ReasonCode::UnknownField,
                                &format!("/event/point/@{}", a.name),
                                "the base schema does not define this point attribute",
                            ));
                        }
                        s.i = look.i;
                        point = Some((text(&src[start..s.i]), attrs));
                        content.push("point".into());
                    }
                    "detail" if detail.is_some() => {
                        return Err(reason(ReasonCode::Duplicate, "/event/detail", "<detail> given twice"));
                    }
                    "detail" => {
                        let scan = scan_detail(src, start)?;
                        let track = match &scan.tracks[..] {
                            [] => None,
                            [(course, speed)] => Some((course.clone(), speed.clone())),
                            _ => {
                                return Err(reason(
                                    ReasonCode::Duplicate,
                                    "/event/detail/track",
                                    "more than one <track> directly inside <detail>",
                                ));
                            }
                        };
                        // Cut the track values out: they travel as primitives.
                        let mut cuts: Vec<(usize, usize)> =
                            track.iter().flat_map(|(c, v)| [c, v]).flatten().map(|a| a.raw).collect();
                        cuts.sort_unstable();
                        let mut kept = Vec::new();
                        let mut at = start;
                        for (a, b) in cuts {
                            kept.extend_from_slice(&src[at..a]);
                            at = b;
                        }
                        kept.extend_from_slice(&src[at..scan.end]);
                        let value = |a: &Option<Attr>| a.as_ref().map(|a| a.value.clone());
                        detail = Some(Detail {
                            text: text(&kept),
                            track: track.as_ref().map(|(c, v)| (value(c), value(v))),
                        });
                        s.i = scan.end;
                        content.push("detail".into());
                    }
                    other => {
                        return Err(reason(
                            ReasonCode::UnknownField,
                            &format!("/event/{other}"),
                            "an event holds only <point> and <detail>",
                        ));
                    }
                }
            }
            Some(_) => return Err(bad("/layout/content", "text directly inside <event>")),
        }
    };
    let epilog_start = s.i;
    s.ws();
    let epilog = text(&src[epilog_start..s.i]);
    if s.i != src.len() {
        return Err(bad("/layout/epilog", "only white space may follow </event>"));
    }
    let Some((point_tag, point)) = point else {
        return Err(reason(ReasonCode::MissingRequired, "/event/point", "an event needs a <point>"));
    };
    Ok(Doc { decl, prolog, event_tag, event, point_tag, point, detail, content, end_tag, epilog })
}

// ---------------------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------------------

/// An `xs:decimal` read exactly: its value, its text with a leading `+` and leading zeros
/// dropped, and how many fraction digits it was written with.
#[derive(Debug, Clone, PartialEq)]
struct Decimal {
    value: f64,
    text: String,
    digits: u32,
}

fn decimal(s: &str) -> Result<Decimal, String> {
    if s.len() > MAX_NUMBER {
        return Err(format!("{s:?} is longer than {MAX_NUMBER} characters"));
    }
    let (neg, body) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let digits_only = |t: &str| t.bytes().all(|c| c.is_ascii_digit());
    if (int.is_empty() && frac.is_empty()) || !digits_only(int) || !digits_only(frac) {
        return Err(format!("{s:?} is not a decimal number"));
    }
    let int = int.trim_start_matches('0');
    let mut text = format!("{}{}", if neg { "-" } else { "" }, if int.is_empty() { "0" } else { int });
    if !frac.is_empty() {
        text.push('.');
        text.push_str(frac);
    }
    let value: f64 = text.parse().map_err(|_| format!("{s:?} is not a decimal number"))?;
    let digits = frac.len() as u32;
    if !value.is_finite() || render(value, digits) != text {
        return Err(format!("{s:?} has more digits than a 64-bit float holds"));
    }
    Ok(Decimal { value, text, digits })
}

/// A number with exactly `digits` fraction digits.
fn render(v: f64, digits: u32) -> String {
    format!("{v:.*}", digits as usize)
}

/// Escape an attribute value for single quotes, as ATAK-CIV CotEvent.escapeXmlText does,
/// plus tab and carriage return so every value survives XML attribute normalization.
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
    out
}

fn is_word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// `\w+(-\w+)*(;[^;]*)?`
fn type_ok(t: &str) -> bool {
    let (main, rest) = t.split_once(';').unwrap_or((t, ""));
    !rest.contains(';') && main.split('-').all(is_word)
}

/// `\w(-\w+)*`
fn how_ok(h: &str) -> bool {
    let mut parts = h.split('-');
    parts.next().is_some_and(|p| p.len() == 1 && is_word(p)) && parts.all(is_word)
}

/// `\d-\w-\w`
fn qos_ok(q: &str) -> bool {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    matches!(q.as_bytes(), [d, b'-', x, b'-', y] if d.is_ascii_digit() && word(*x) && word(*y))
}

/// The envelope kind for a CoT type, from its first component.
fn kind(t: &str) -> &'static str {
    match t.split(['-', ';']).next() {
        Some("a") => "track",
        Some("b") => "observation",
        _ => "message",
    }
}

/// Collects reasons and extensions while one event is decoded.
struct Decoder {
    reasons: Vec<Reason>,
    ext: BTreeMap<String, Value>,
}

impl Decoder {
    fn push(&mut self, code: ReasonCode, path: &str, detail: impl Into<String>) {
        self.reasons.push(reason(code, path, detail));
    }

    /// A required attribute's value.
    fn required<'v>(&mut self, path: &str, v: Option<&'v str>) -> Option<&'v str> {
        if v.is_none() {
            self.push(ReasonCode::MissingRequired, path, "required by the CoT schema");
        }
        v
    }

    /// A string carried as written, checked by `ok` when given.
    fn carry(&mut self, path: &str, v: Option<&str>, ok: Option<fn(&str) -> bool>, rule: &str) {
        let Some(v) = v else { return };
        if ok.is_some_and(|ok| !ok(v)) {
            self.push(ReasonCode::BadFormat, path, format!("{v:?} does not match {rule}"));
            return;
        }
        self.ext.insert(path.to_owned(), Value::from(v));
    }

    /// A required decimal; its fraction digits ride in `<path>/digits`.
    fn number(&mut self, path: &str, v: Option<&str>) -> Option<f64> {
        let v = self.required(path, v)?;
        match decimal(v) {
            Ok(d) => {
                self.ext.insert(format!("{path}/digits"), Value::from(d.digits));
                Some(d.value)
            }
            Err(e) => {
                self.push(ReasonCode::BadFormat, path, e);
                None
            }
        }
    }

    /// A required UTC time.
    fn time(&mut self, path: &str, v: Option<&str>, digits: bool) -> Option<Instant> {
        let v = self.required(path, v)?;
        match parse_rfc3339_utc(v) {
            Some(t) => {
                if digits {
                    self.ext.insert(format!("{path}/digits"), Value::from(rfc3339_fraction_digits(v)));
                }
                Some(t)
            }
            None => {
                self.push(
                    ReasonCode::BadFormat,
                    path,
                    format!(
                        "{v:?} is not YYYY-MM-DDThh:mm:ss[.f]Z in UTC from 1970 on, with at most 9 fraction digits"
                    ),
                );
                None
            }
        }
    }

    fn in_range(&mut self, path: &str, v: Option<f64>, ok: bool, what: &str) -> Option<f64> {
        if v.is_some() && !ok {
            self.push(ReasonCode::OutOfRange, path, format!("{} is outside {what}", v.unwrap_or_default()));
            return None;
        }
        v
    }
}

impl Adapter for Cot {
    fn id(&self) -> &'static str {
        "cot"
    }
    fn content_type(&self) -> &'static str {
        "application/xml"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/cot.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let doc = parse(src).map_err(|r| vec![r])?;
        let mut d = Decoder { reasons: Vec::new(), ext: BTreeMap::new() };
        if let Some(decl) = &doc.decl {
            d.ext.insert("/xml_decl".into(), Value::from(decl.clone()));
        }
        let ev = |n: &str| doc.event_attr(n);
        let pt = |n: &str| doc.point_attr(n);
        let (version, uid, ty, how, opex, qos, access) =
            (ev("version"), ev("uid"), ev("type"), ev("how"), ev("opex"), ev("qos"), ev("access"));
        let (time, start, stale) = (ev("time"), ev("start"), ev("stale"));
        let (lat, lon, hae, ce, le) = (pt("lat"), pt("lon"), pt("hae"), pt("ce"), pt("le"));

        if let Some(v) = d.required("/event/@version", version) {
            match decimal(v) {
                Ok(n) if n.value >= 2.0 => d.carry("/event/@version", Some(v), None, ""),
                _ => d.push(
                    ReasonCode::NotAllowedValue,
                    "/event/@version",
                    format!("{v:?} is not a decimal of 2 or more"),
                ),
            }
        }
        let uid = d.required("/event/@uid", uid);
        if uid == Some("") {
            d.push(ReasonCode::EmptyValue, "/event/@uid", "an empty uid names nothing");
        }
        let ty = d.required("/event/@type", ty);
        d.carry("/event/@type", ty, Some(type_ok), "\\w+(-\\w+)*(;[^;]*)?");
        d.carry("/event/@how", how, Some(how_ok), "\\w(-\\w+)*");
        d.carry("/event/@opex", opex, None, "");
        d.carry("/event/@qos", qos, Some(qos_ok), "\\d-\\w-\\w");
        d.carry("/event/@access", access, None, "");

        let observed = d.time("/event/@time", time, true);
        let valid_from = d.time("/event/@start", start, false);
        d.carry("/event/@start", start, None, "");
        let valid_until = d.time("/event/@stale", stale, true);
        if let (Some(a), Some(b)) = (valid_from, valid_until)
            && b < a
        {
            d.push(ReasonCode::OutOfRange, "/event/@stale", "stale is before start: the validity interval is inverted");
        }

        let lat = d.number("/event/point/@lat", lat);
        let lat = d.in_range("/event/point/@lat", lat, lat.is_some_and(|v| (-90.0..=90.0).contains(&v)), "-90 to 90");
        let lon = d.number("/event/point/@lon", lon);
        let lon =
            d.in_range("/event/point/@lon", lon, lon.is_some_and(|v| (-180.0..=180.0).contains(&v)), "-180 to 180");
        let hae = d.number("/event/point/@hae", hae);
        for (p, v) in [("/event/point/@ce", ce), ("/event/point/@le", le)] {
            if let Some(v) = d.required(p, v) {
                match decimal(v) {
                    Ok(_) => d.carry(p, Some(v), None, ""),
                    Err(e) => d.push(ReasonCode::BadFormat, p, e),
                }
            }
        }

        let (mut course, mut speed) = (Tri::Absent, Tri::Absent);
        if let Some(detail) = &doc.detail {
            d.ext.insert("/event/detail".into(), Value::from(detail.text.clone()));
            if let Some((c, v)) = &detail.track {
                let p = "/event/detail/track/@course";
                let c = d.number(p, c.as_deref());
                let c = d.in_range(p, c, c.is_some_and(|v| (0.0..360.0).contains(&v)), "0 to under 360");
                course = c.map_or(Tri::Absent, |v| {
                    Tri::Present(Course { value_deg: v, reference: Tri::Present("true".into()) })
                });
                let p = "/event/detail/track/@speed";
                let v = d.number(p, v.as_deref());
                let v = d.in_range(p, v, v.is_some_and(|v| v >= 0.0), "0 or more");
                speed = v.map_or(Tri::Absent, Tri::Present);
            }
        }
        let Decoder { reasons, ext } = d;
        let (Some(uid), Some(ty), Some(observed), Some(valid_until), Some(lat), Some(lon), Some(hae), true) =
            (uid, ty, observed, valid_until, lat, lon, hae, reasons.is_empty())
        else {
            return Err(reasons);
        };
        let altitude = match fields::means(FIELDS, "/event/point/@hae", if hae == UNKNOWN { "9999999" } else { "" }) {
            Some(Means::Unknown) => Tri::Unknown,
            _ => Tri::Present(Altitude { value_m: hae, reference: Tri::Present("HAE".into()) }),
        };
        let rec = Record {
            entity_id: format!("cot:{uid}"),
            kind: kind(ty),
            native_id: uid.to_owned(),
            observed_at: Tri::Present(observed),
            source_clock: Tri::Absent,
            valid_until: Tri::Present(valid_until),
            space: Tri::Present(Space {
                datum: Tri::Present("WGS84".into()),
                position: Tri::Present(Position { lat_deg: lat, lon_deg: lon }),
                altitude,
                course,
                speed_mps: speed,
            }),
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
            originator: Tri::Unknown,
            extensions: ext,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![bad("", "a CoT event is one envelope")]);
        };
        encode_one(env).map_err(|r| vec![r])
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let doc = parse(src).map_err(|r| vec![r])?;
        let mut out: Vec<(String, String)> = Vec::new();
        let mut push = |p: &str, v: String| out.push((p.to_owned(), v));
        if let Some(decl) = &doc.decl {
            push("/xml_decl", decl.clone());
        }
        push("/layout/prolog", format!("{:?}", doc.prolog));
        push("/layout/event_tag", doc.event_tag.clone());
        // Numbers compare by value at their written precision; their spelling is in the tags.
        let mut number = |p: &str, v: &str| match decimal(v) {
            Ok(d) => {
                push(p, d.text);
                push(&format!("{p}/digits"), d.digits.to_string());
            }
            Err(_) => push(p, v.to_owned()),
        };
        let mut rest = Vec::new();
        for a in &doc.event {
            let p = format!("/event/@{}", a.name);
            match a.name.as_str() {
                "time" | "stale" => rest.push((p.clone(), a.value.clone(), Some(rfc3339_fraction_digits(&a.value)))),
                _ => rest.push((p, a.value.clone(), None)),
            }
        }
        for a in &doc.point {
            let p = format!("/event/point/@{}", a.name);
            if matches!(a.name.as_str(), "lat" | "lon" | "hae") {
                number(&p, &a.value);
            } else {
                rest.push((p, a.value.clone(), None));
            }
        }
        if let Some(detail) = &doc.detail
            && let Some((c, v)) = &detail.track
        {
            for (p, v) in [("/event/detail/track/@course", c), ("/event/detail/track/@speed", v)] {
                if let Some(v) = v {
                    number(p, v);
                }
            }
        }
        for (p, v, digits) in rest {
            out.push((p.clone(), v));
            if let Some(n) = digits {
                out.push((format!("{p}/digits"), n.to_string()));
            }
        }
        out.push(("/layout/point_tag".into(), doc.point_tag.clone()));
        if let Some(detail) = &doc.detail {
            out.push(("/event/detail".into(), detail.text.clone()));
        }
        out.push(("/layout/content".into(), doc.content.join(" ")));
        out.push(("/layout/end_tag".into(), doc.end_tag.clone()));
        out.push(("/layout/epilog".into(), format!("{:?}", doc.epilog)));
        Ok(out)
    }
}

/// Rebuild one event in the canonical form from a validated envelope.
fn encode_one(env: &Envelope) -> Result<Vec<u8>, Reason> {
    let ext_str = |p: &str| build::ext(env, p).and_then(Value::as_str);
    let need =
        |p: &str| ext_str(p).ok_or_else(|| reason(ReasonCode::MissingRequired, p, "extension needed to rebuild"));
    let digits = |p: &str| -> Result<u32, Reason> {
        build::ext(env, p)
            .and_then(Value::as_u64)
            .filter(|&n| n <= MAX_NUMBER as u64)
            .map(|n| n as u32)
            .ok_or_else(|| reason(ReasonCode::MissingRequired, p, "fraction digit count needed to rebuild"))
    };
    let instant = |t: &Tri<Instant>, p: &str, what: &str| -> Result<String, Reason> {
        let Tri::Present(t) = t else {
            return Err(reason(ReasonCode::MissingRequired, what, "CoT needs this time"));
        };
        format_rfc3339_utc(*t, digits(p)?).ok_or_else(|| {
            reason(
                ReasonCode::OutOfRange,
                what,
                "the time has more precision than its fraction digits, or is past 9999",
            )
        })
    };

    let mut out = String::new();
    if let Some(decl) = ext_str("/xml_decl") {
        if xml_decl(decl.as_bytes())?.as_deref() != Some(decl) {
            return Err(bad("/xml_decl", "not an XML declaration"));
        }
        out.push_str(decl);
    }
    let uid = env
        .identity
        .crosswalk
        .iter()
        .find(|c| c.system == "cot")
        .map(|c| c.native_id.as_str())
        .ok_or_else(|| reason(ReasonCode::MissingRequired, "/identity/crosswalk", "no cot native ID"))?;
    let mut attrs: Vec<(&str, String)> = vec![
        ("version", need("/event/@version")?.to_owned()),
        ("uid", uid.to_owned()),
        ("type", need("/event/@type")?.to_owned()),
        ("time", instant(&env.time.observed_at, "/event/@time/digits", "/time/observed_at")?),
        ("start", need("/event/@start")?.to_owned()),
        ("stale", instant(&env.time.valid_until, "/event/@stale/digits", "/time/valid_until")?),
    ];
    for name in ["how", "opex", "qos", "access"] {
        if let Some(v) = ext_str(&format!("/event/@{name}")) {
            attrs.push((name, v.to_owned()));
        }
    }
    out.push_str("<event");
    for (name, v) in &attrs {
        out.push_str(&format!(" {name}='{}'", escape(v)));
    }
    out.push('>');

    let Tri::Present(space) = &env.space else {
        return Err(reason(ReasonCode::MissingRequired, "/space", "a CoT event has a point"));
    };
    let Tri::Present(pos) = &space.position else {
        return Err(reason(ReasonCode::MissingRequired, "/space/position", "CoT has no unknown position"));
    };
    let hae = match &space.altitude {
        Tri::Present(a) if a.reference == Tri::Present("HAE".into()) => a.value_m,
        Tri::Present(_) => {
            return Err(reason(ReasonCode::NotAllowedValue, "/space/altitude/reference", "CoT hae is HAE"));
        }
        Tri::Unknown => UNKNOWN,
        Tri::Absent => return Err(reason(ReasonCode::MissingRequired, "/space/altitude", "CoT needs hae")),
    };
    let hae_text = render(hae, digits("/event/point/@hae/digits")?);
    if matches!(space.altitude, Tri::Present(_)) && decimal(&hae_text).is_ok_and(|d| d.value == UNKNOWN) {
        return Err(reason(ReasonCode::OutOfRange, "/space/altitude/value_m", "CoT would read this hae as unknown"));
    }
    out.push_str(&format!(
        "<point lat='{}' lon='{}' hae='{}' ce='{}' le='{}' />",
        render(pos.lat_deg, digits("/event/point/@lat/digits")?),
        render(pos.lon_deg, digits("/event/point/@lon/digits")?),
        hae_text,
        escape(need("/event/point/@ce")?),
        escape(need("/event/point/@le")?),
    ));

    let course = match &space.course {
        Tri::Present(c) if c.reference == Tri::Present("true".into()) => {
            Some(render(c.value_deg, digits("/event/detail/track/@course/digits")?))
        }
        Tri::Present(_) => {
            return Err(reason(ReasonCode::NotAllowedValue, "/space/course/reference", "CoT track course is true"));
        }
        Tri::Unknown => return Err(reason(ReasonCode::NotAllowedValue, "/space/course", "CoT has no unknown course")),
        Tri::Absent => None,
    };
    let speed = match &space.speed_mps {
        Tri::Present(v) => Some(render(*v, digits("/event/detail/track/@speed/digits")?)),
        Tri::Unknown => {
            return Err(reason(ReasonCode::NotAllowedValue, "/space/speed_mps", "CoT has no unknown speed"));
        }
        Tri::Absent => None,
    };
    match ext_str("/event/detail") {
        Some(detail) => out.push_str(&fill_detail(detail, course, speed)?),
        None if course.is_some() || speed.is_some() => {
            return Err(reason(ReasonCode::MissingRequired, "/event/detail", "course and speed travel in a <track>"));
        }
        None => {}
    }
    out.push_str("</event>");
    Ok(out.into_bytes())
}

/// Put track@course and track@speed back into the carried `<detail>`.
fn fill_detail(detail: &str, course: Option<String>, speed: Option<String>) -> Result<String, Reason> {
    const P: &str = "/event/detail";
    let b = detail.as_bytes();
    let scan = scan_detail(b, 0)?;
    if scan.end != b.len() {
        return Err(bad(P, "the carried detail is not one element"));
    }
    let mut inserts: Vec<(usize, String)> = Vec::new();
    match &scan.tracks[..] {
        [] if course.is_none() && speed.is_none() => {}
        [] => return Err(reason(ReasonCode::MissingRequired, P, "course and speed travel in a <track>")),
        [(c, v)] => {
            for (attr, value, name) in [(c, &course, "course"), (v, &speed, "speed")] {
                match (attr, value) {
                    (Some(a), Some(value)) if a.raw.0 == a.raw.1 => inserts.push((a.raw.0, value.clone())),
                    (None, None) => {}
                    _ => {
                        return Err(bad(&format!("{P}/track/@{name}"), "the track value and the envelope disagree"));
                    }
                }
            }
        }
        _ => return Err(reason(ReasonCode::Duplicate, P, "more than one <track>")),
    }
    inserts.sort();
    let mut out = String::with_capacity(detail.len() + 32);
    let mut at = 0;
    for (pos, value) in inserts {
        out.push_str(detail.get(at..pos).ok_or_else(|| bad(P, "bad track position"))?);
        out.push_str(&value);
        at = pos;
    }
    out.push_str(detail.get(at..).ok_or_else(|| bad(P, "bad track position"))?);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_keep_their_written_precision() {
        let d = decimal("+045.50").unwrap();
        assert_eq!((d.value, d.text.as_str(), d.digits), (45.5, "45.50", 2));
        assert_eq!(render(d.value, d.digits), "45.50");
        assert_eq!(decimal("-0.0").unwrap().text, "-0.0");
        assert_eq!(decimal(".5").unwrap().text, "0.5");
        assert!(decimal("1e5").is_err());
        assert!(decimal("").is_err());
        assert!(decimal("-").is_err());
        assert!(decimal("30.000000000000000000001").is_err(), "more digits than a float holds");
    }

    #[test]
    fn references() {
        assert_eq!(decode_refs(b"a&amp;b&#39;&#x41;", "").unwrap(), "a&b'A");
        assert!(decode_refs(b"&xxe;", "").is_err());
        assert!(decode_refs(b"&#0;", "").is_err());
        assert!(decode_refs(b"a & b", "").is_err());
        assert_eq!(decode_refs(escape("<'\"&\n>").as_bytes(), "").unwrap(), "<'\"&\n>");
    }

    #[test]
    fn patterns() {
        assert!(type_ok("a-f-G-U-C") && type_ok("a-f-G;extra") && !type_ok("a--f") && !type_ok("a;b;c"));
        assert!(how_ok("m-g") && how_ok("h-g-i-g-o") && !how_ok("mg-x") && !how_ok(""));
        assert!(qos_ok("1-r-c") && !qos_ok("1-r-cc") && !qos_ok("x-r-c"));
        assert_eq!((kind("a-f-G"), kind("b-d"), kind("t-s")), ("track", "observation", "message"));
    }

    #[test]
    fn refuses_dtds_entities_and_processing_instructions() {
        let base = "<event version='2.0' uid='U' type='a-f-G' time='2026-12-16T00:00:00Z' start='2026-12-16T00:00:00Z' stale='2026-12-16T00:01:00Z'><point lat='1' lon='2' hae='3' ce='4' le='5' />";
        assert!(parse(format!("{base}</event>").as_bytes()).is_ok());
        assert!(parse(format!("<!DOCTYPE event [<!ENTITY x 'y'>]>{base}</event>").as_bytes()).is_err());
        assert!(parse(format!("<?pi x?>{base}</event>").as_bytes()).is_err());
        assert!(parse(format!("{base}<detail><?pi x?></detail></event>").as_bytes()).is_err());
        assert!(parse(format!("{base}<detail>&x;</detail></event>").as_bytes()).is_err());
        assert!(parse(format!("{base}<detail><a></b></detail></event>").as_bytes()).is_err());
        let deep = format!("{base}<detail>{}{}</detail></event>", "<a>".repeat(40), "</a>".repeat(40));
        assert!(parse(deep.as_bytes()).is_err());
    }

    #[test]
    fn track_values_are_cut_out_and_put_back() {
        let src = "<event version='2.0' uid='U' type='a-f-G' time='2026-12-16T00:00:00Z' start='2026-12-16T00:00:00Z' stale='2026-12-16T00:01:00Z'><point lat='1' lon='2' hae='3' ce='4' le='5' /><detail><track course='90.5' speed='3.00' slope='1'/></detail></event>";
        let doc = parse(src.as_bytes()).unwrap();
        let detail = doc.detail.unwrap();
        assert_eq!(detail.text, "<detail><track course='' speed='' slope='1'/></detail>");
        assert_eq!(detail.track, Some((Some("90.5".into()), Some("3.00".into()))));
        let back = fill_detail(&detail.text, Some("90.5".into()), Some("3.00".into())).unwrap();
        assert_eq!(back, "<detail><track course='90.5' speed='3.00' slope='1'/></detail>");
        assert!(fill_detail(&detail.text, None, None).is_err());
    }
}
