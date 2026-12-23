//! What every ASTERIX category shares: the data block, the record's FSPEC, the item forms of
//! ASTERIX Part 1 (EUROCONTROL-SPEC-0149, edition 3.1), and the encoder that rebuilds them. A
//! category gives its User Application Profile as a table of [`Item`]s; its adapter maps the
//! fields this module reads.
//!
//! A field is named by its item and subfield, such as `I010/SAC`, under its record's pointer
//! `/records/<i>`. Spare bits, lengths, counts, FX bits and presence bits are read as fields
//! too, so the round trip can name a difference in them, but [`framing`] says they carry no data.

use std::collections::BTreeMap;

use pidgin_core::{Envelope, Reason, ReasonCode};
use serde_json::Value;

use crate::PublicSpec;
use crate::bits::{BitReader, BitWriter, hex, unhex};
use crate::build::{self, reason};
use crate::fields::Target;

pub(crate) const PART_1: PublicSpec = PublicSpec {
    title: "EUROCONTROL Specification for Surveillance Data Exchange, Part 1: All Purpose Structured EUROCONTROL Surveillance Information Exchange (ASTERIX) (EUROCONTROL-SPEC-0149), edition 3.1",
    url: "https://www.eurocontrol.int/publication/eurocontrol-specification-surveillance-data-exchange-part-i",
};

/// A category's field rule: pointer, target, meaning and any special values.
macro_rules! rule {
    ($p:expr, $t:expr, $m:expr) => {
        FieldRule { pointer: $p, target: $t, meaning: $m, specials: &[] }
    };
    ($p:expr, $t:expr, $m:expr, [$($s:expr),* $(,)?]) => {
        FieldRule { pointer: $p, target: $t, meaning: $m, specials: &[$($s),*] }
    };
}
pub(crate) use rule;

pub(crate) const PT: Target = Target::Passthrough;
pub(crate) const FR: Target = Target::Framing;
pub(crate) const NOT_SENT: &str = "The item was not sent; the extension is omitted, never defaulted";

/// One category of the edition its adapter reads.
pub(crate) struct Category {
    pub number: u8,
    pub edition: &'static str,
    /// The User Application Profile, FRN 1 first.
    pub uap: &'static [Item],
}

/// One subfield.
#[derive(Debug, Clone, Copy)]
pub(crate) enum K {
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
    /// This many whole octets, carried as lowercase hex.
    Hex(usize),
}
use K::{Chars, Hex, I, Octal, Spare, U};

/// Subfields in order, each with its name under its item.
pub(crate) type Subs = &'static [(&'static str, K)];

#[derive(Debug, Clone, Copy)]
pub(crate) enum Item {
    Fixed(&'static str, Subs),
    /// One-octet parts, each seven bits and an FX bit that says another follows.
    Extended(&'static str, &'static [Subs]),
    /// Seven-bit codes, one an octet, each with an FX bit that says another follows. Carried as
    /// one list, `<item>/codes`.
    Codes(&'static str),
    /// REP, an octet that counts them, then that many copies of a fixed-length layout.
    Repetitive(&'static str, Subs),
    /// One octet of presence bits, then the subitems it flags; `SpareFrn` where the edition
    /// defines none. No category read here extends the presence octet.
    Compound(&'static str, &'static [Item]),
    /// RE or SP: a length octet that counts itself, then opaque octets.
    Explicit(&'static str),
    /// An item this adapter does not read, by its title.
    Unsupported(&'static str),
    SpareFrn,
}

fn bits(k: K) -> usize {
    match k {
        U(n) | I(n) | Spare(n) => n,
        Octal => 12,
        Chars => 48,
        Hex(n) => n * 8,
    }
}

/// A subfield value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Raw {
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
    fn of(v: &Value) -> Option<Raw> {
        match v {
            Value::String(s) => Some(Raw::Text(s.clone())),
            Value::Array(a) => {
                a.iter().map(|c| c.as_u64().and_then(|c| u8::try_from(c).ok())).collect::<Option<_>>().map(Raw::Codes)
            }
            _ => v.as_i64().map(Raw::Int),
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

/// One record: its octets, its FSPEC and its fields by name, in source order.
pub(crate) struct Rec {
    pub bytes: Vec<u8>,
    fspec: Vec<u8>,
    pub fields: Vec<(String, Raw)>,
}

impl Rec {
    pub fn get(&self, name: &str) -> Option<&Raw> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        if let Raw::Int(i) = self.get(name)? { Some(*i) } else { None }
    }

    /// The fields no primitive carries, as extensions under the record's pointer `p`.
    pub fn extensions(&self, p: &str, mapped: &[&str]) -> BTreeMap<String, Value> {
        let kept = self.fields.iter().filter(|(n, _)| !mapped.contains(&n.as_str()) && !framing(n));
        kept.map(|(n, v)| (format!("{p}/{n}"), v.json())).collect()
    }
}

/// Whether a field carries no data of its own: the encoder rebuilds it.
fn framing(name: &str) -> bool {
    name.contains("/FX/") || matches!(name.rsplit('/').next(), Some("spare" | "len" | "REP" | "presence"))
}

/// What reading one record needs: the category, the bytes and how far it has read.
struct Reader<'a> {
    cat: &'a Category,
    data: &'a [u8],
    at: usize,
    p: &'a str,
    fields: Vec<(String, Raw)>,
}

impl<'a> Reader<'a> {
    fn fail<T>(&self, code: ReasonCode, name: &str, detail: String) -> Result<T, Reason> {
        Err(reason(code, &format!("{}/{name}", self.p), detail))
    }

    fn take(&mut self, n: usize, name: &str) -> Result<&'a [u8], Reason> {
        let Some(octets) = self.data.get(self.at..self.at + n) else {
            return self.fail(ReasonCode::BadFormat, name, "the record ends inside the item".into());
        };
        self.at += n;
        Ok(octets)
    }

    fn octet(&mut self, name: &str) -> Result<u8, Reason> {
        Ok(self.take(1, name)?[0])
    }

    /// Read `subs` as whole octets; an extended item's part has its FX bit left over.
    fn subs(&mut self, name: &str, subs: Subs) -> Result<(), Reason> {
        let octets = self.take(octets(subs), name)?;
        let mut r = BitReader::new(octets, octets.len() * 8);
        for (sub, k) in subs {
            let v = match k {
                U(n) | Spare(n) => r.u(*n).map(|v| Raw::Int(v as i64)),
                I(n) => r.i(*n).map(Raw::Int),
                Octal => r.u(12).map(|v| Raw::Text(format!("{v:04o}"))),
                Chars => (0..8).map(|_| r.u(6).map(|c| c as u8)).collect::<Option<_>>().map(Raw::Codes),
                Hex(n) => {
                    (0..*n).map(|_| r.u(8).map(|o| o as u8)).collect::<Option<Vec<u8>>>().map(|o| Raw::Text(hex(&o)))
                }
            };
            // The octets just taken hold every subfield.
            self.fields.extend(v.map(|v| (format!("{name}/{sub}"), v)));
        }
        Ok(())
    }

    fn item(&mut self, item: Item) -> Result<(), Reason> {
        match item {
            Item::Fixed(name, subs) => self.subs(name, subs)?,
            Item::Extended(name, parts) => {
                for (e, subs) in parts.iter().enumerate() {
                    self.subs(name, subs)?;
                    let fx = self.data[self.at - 1] & 1;
                    self.fields.push((format!("{name}/FX/{e}"), Raw::Int(i64::from(fx))));
                    if fx == 0 {
                        break;
                    }
                    if e + 1 == parts.len() {
                        let detail = format!("set on the last part edition {} defines", self.cat.edition);
                        return self.fail(ReasonCode::NotAllowedValue, &format!("{name}/FX/{e}"), detail);
                    }
                }
            }
            Item::Codes(name) => {
                let mut codes = vec![];
                loop {
                    let b = self.octet(name)?;
                    codes.push(b >> 1);
                    if b & 1 == 0 {
                        break;
                    }
                }
                self.fields.push((format!("{name}/codes"), Raw::Codes(codes)));
            }
            Item::Repetitive(name, subs) => {
                let rep = self.octet(name)?;
                self.fields.push((format!("{name}/REP"), Raw::Int(i64::from(rep))));
                for k in 0..rep {
                    self.subs(&format!("{name}/{k}"), subs)?;
                }
            }
            Item::Compound(name, children) => {
                let presence = self.octet(name)?;
                self.fields.push((format!("{name}/presence"), Raw::Text(hex(&[presence]))));
                for bit in 0..8 {
                    if presence >> (7 - bit) & 1 == 0 {
                        continue;
                    }
                    match children.get(bit) {
                        None | Some(Item::SpareFrn) => {
                            let detail =
                                format!("bit {} flags a subitem edition {} does not define", 8 - bit, self.cat.edition);
                            return self.fail(ReasonCode::NotAllowedValue, &format!("{name}/presence"), detail);
                        }
                        Some(child) => self.item(*child)?,
                    }
                }
            }
            Item::Explicit(name) => {
                let field = format!("{name}/len");
                let len = usize::from(self.octet(&field)?);
                if len == 0 {
                    return self.fail(
                        ReasonCode::BadFormat,
                        &field,
                        "length 0: the length counts its own octet".into(),
                    );
                }
                let body = self.take(len - 1, &field)?;
                self.fields.push((field, Raw::Int(len as i64)));
                self.fields.push((format!("{name}/data"), Raw::Text(hex(body))));
            }
            // Refused where they are flagged, so nothing reads one.
            Item::Unsupported(_) | Item::SpareFrn => {}
        }
        Ok(())
    }
}

/// Whole octets `subs` takes, an FX bit included.
fn octets(subs: Subs) -> usize {
    subs.iter().map(|(_, k)| bits(*k)).sum::<usize>().div_ceil(8)
}

fn read_record(cat: &Category, data: &[u8], p: &str) -> Result<Rec, Reason> {
    let mut r = Reader { cat, data, at: 0, p, fields: vec![] };
    let mut fspec = vec![];
    loop {
        let b = r.octet("fspec")?;
        fspec.push(b);
        if b & 1 == 0 {
            break;
        }
        if fspec.len() == cat.uap.len().div_ceil(7) {
            return r.fail(ReasonCode::NotAllowedValue, "fspec", format!("FSPEC extends past FRN {}", cat.uap.len()));
        }
    }
    for (i, item) in cat.uap.iter().enumerate() {
        if fspec.get(i / 7).is_none_or(|b| b >> (7 - i % 7) & 1 == 0) {
            continue;
        }
        let refuse = |detail| r.fail(ReasonCode::NotAllowedValue, "fspec", format!("FRN {} {detail}", i + 1));
        match *item {
            Item::Unsupported(title) => return refuse(format!("({title}) is not supported by this adapter")),
            Item::SpareFrn => return refuse("is spare and must not be set".into()),
            item => r.item(item)?,
        }
    }
    Ok(Rec { bytes: data[..r.at].to_vec(), fspec, fields: r.fields })
}

/// Every record of one data block. `Err` when the block's framing cannot be read: without an
/// item's layout, nothing after it can be found.
pub(crate) fn read(cat: &Category, src: &[u8]) -> Result<Vec<Rec>, Vec<Reason>> {
    let one = |code, path: &str, d: String| Err(vec![reason(code, path, d)]);
    let [number, hi, lo, ..] = src else {
        return one(ReasonCode::BadFormat, "", format!("a data block has at least 3 octets, found {}", src.len()));
    };
    if *number != cat.number {
        return one(ReasonCode::NotAllowedValue, "/cat", format!("category {number} is not {}", cat.number));
    }
    let len = usize::from(u16::from_be_bytes([*hi, *lo]));
    if len != src.len() {
        return one(ReasonCode::BadFormat, "/len", format!("LEN says {len} octets, the data block has {}", src.len()));
    }
    if len == 3 {
        return one(ReasonCode::BadFormat, "/len", "a data block carries at least one record".into());
    }
    let mut records = vec![];
    let mut at = 3;
    while at < len {
        let rec = read_record(cat, &src[at..], &format!("/records/{}", records.len())).map_err(|r| vec![r])?;
        at += rec.bytes.len();
        records.push(rec);
    }
    Ok(records)
}

/// Every field of a data block, for the round trip.
pub(crate) fn source_fields(cat: &Category, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
    let records = read(cat, src)?;
    let mut out = vec![("/cat".to_owned(), cat.number.to_string()), ("/len".to_owned(), src.len().to_string())];
    for (i, rec) in records.iter().enumerate() {
        out.push((format!("/records/{i}/fspec"), hex(&rec.fspec)));
        out.extend(rec.fields.iter().map(|(n, v)| (format!("/records/{i}/{n}"), v.text())));
    }
    Ok(out)
}

/// What a record's primitives write back, by field name. Every other field comes from the
/// envelope's extensions.
pub(crate) type Mapped = BTreeMap<&'static str, i64>;

/// Rebuild a data block. `mapped` gives the fields each envelope's primitives carry, from the
/// envelope and its record's pointer.
pub(crate) fn write(
    cat: &Category,
    envelopes: &[Envelope],
    mapped: impl Fn(&Envelope, &str) -> Result<Mapped, Reason>,
) -> Result<Vec<u8>, Vec<Reason>> {
    if envelopes.is_empty() {
        return Err(vec![reason(ReasonCode::BadFormat, "", "a data block carries at least one record")]);
    }
    let mut body = vec![];
    for (k, env) in envelopes.iter().enumerate() {
        let p = format!("/records/{k}");
        let record = mapped(env, &p).and_then(|mapped| Writer { env, mapped, p }.record(cat));
        body.extend(record.map_err(|r| vec![r])?);
    }
    let Ok(len) = u16::try_from(body.len() + 3) else {
        return Err(vec![reason(ReasonCode::OutOfRange, "/len", "the records exceed 65535 octets")]);
    };
    let mut out = vec![cat.number];
    out.extend(len.to_be_bytes());
    out.extend(body);
    Ok(out)
}

struct Writer<'a> {
    env: &'a Envelope,
    mapped: Mapped,
    p: String,
}

impl Writer<'_> {
    fn get(&self, field: &str) -> Option<Raw> {
        match self.mapped.get(field) {
            Some(v) => Some(Raw::Int(*v)),
            None => build::ext(self.env, &format!("{}/{field}", self.p)).and_then(Raw::of),
        }
    }

    fn does_not_fit(&self, field: &str) -> Reason {
        reason(ReasonCode::OutOfRange, &format!("{}/{field}", self.p), "does not fit the item")
    }

    /// Whether any subfield with data has a value.
    fn has(&self, name: &str, subs: Subs) -> bool {
        subs.iter().any(|(sub, k)| !matches!(k, Spare(_)) && self.get(&format!("{name}/{sub}")).is_some())
    }

    /// `subs`, then `fx` when they are a part of an extended item.
    fn subs(&self, name: &str, subs: Subs, fx: Option<bool>) -> Result<Vec<u8>, Reason> {
        let mut w = BitWriter::new();
        for (sub, kind) in subs {
            let field = format!("{name}/{sub}");
            let v = match kind {
                Spare(_) => Raw::Int(0),
                _ => self.get(&field).ok_or_else(|| {
                    reason(ReasonCode::MissingRequired, &format!("{}/{field}", self.p), "needed to rebuild")
                })?,
            };
            put(&mut w, *kind, &v).ok_or_else(|| self.does_not_fit(&field))?;
        }
        if let Some(fx) = fx {
            w.u(u64::from(fx), 1);
        }
        Ok(w.into_bytes())
    }

    /// The item's octets; `None` when the envelope has nothing for it.
    fn item(&self, item: Item) -> Result<Option<Vec<u8>>, Reason> {
        let mut out = vec![];
        match item {
            Item::Fixed(name, subs) if self.has(name, subs) => out = self.subs(name, subs, None)?,
            Item::Extended(name, parts) => {
                let sent = parts.iter().take_while(|subs| self.has(name, subs)).count();
                for (e, subs) in parts.iter().take(sent).enumerate() {
                    out.extend(self.subs(name, subs, Some(e + 1 < sent))?);
                }
            }
            Item::Codes(name) => {
                let field = format!("{name}/codes");
                if let Some(Raw::Codes(codes)) = self.get(&field) {
                    for (k, c) in codes.iter().enumerate() {
                        if *c > 127 {
                            return Err(self.does_not_fit(&field));
                        }
                        out.push(c << 1 | u8::from(k + 1 < codes.len()));
                    }
                }
            }
            Item::Repetitive(name, subs) => {
                let rep = (0..=255).take_while(|k| self.has(&format!("{name}/{k}"), subs)).count();
                if rep > 0 {
                    out.push(u8::try_from(rep).map_err(|_| self.does_not_fit(&format!("{name}/REP")))?);
                }
                for k in 0..rep {
                    out.extend(self.subs(&format!("{name}/{k}"), subs, None)?);
                }
            }
            Item::Compound(_, children) => {
                let mut presence = 0;
                for (bit, child) in children.iter().enumerate() {
                    if let Some(octets) = self.item(*child)? {
                        presence |= 0x80 >> bit;
                        out.extend(octets);
                    }
                }
                if presence != 0 {
                    out.insert(0, presence);
                }
            }
            Item::Explicit(name) => {
                let field = format!("{name}/data");
                if let Some(v) = build::ext(self.env, &format!("{}/{field}", self.p)) {
                    let data = v.as_str().and_then(unhex).ok_or_else(|| {
                        reason(ReasonCode::BadFormat, &format!("{}/{field}", self.p), "lowercase hex octets")
                    })?;
                    out.push(u8::try_from(data.len() + 1).map_err(|_| self.does_not_fit(&field))?);
                    out.extend(data);
                }
            }
            Item::Fixed(..) | Item::Unsupported(_) | Item::SpareFrn => {}
        }
        Ok((!out.is_empty()).then_some(out))
    }

    fn record(&self, cat: &Category) -> Result<Vec<u8>, Reason> {
        let mut fspec = vec![0u8];
        let mut items = vec![];
        for (i, item) in cat.uap.iter().enumerate() {
            if let Some(octets) = self.item(*item)? {
                while fspec.len() <= i / 7 {
                    let last = fspec.len() - 1;
                    fspec[last] |= 1;
                    fspec.push(0);
                }
                fspec[i / 7] |= 0x80 >> (i % 7);
                items.extend(octets);
            }
        }
        fspec.extend(items);
        Ok(fspec)
    }
}

/// Write one subfield; `None` when the value does not fit.
fn put(w: &mut BitWriter, kind: K, v: &Raw) -> Option<()> {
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
        (Hex(n), Raw::Text(s)) => {
            for o in unhex(s).filter(|o| o.len() == n)? {
                w.u(u64::from(o), 8);
            }
        }
        _ => return None,
    }
    Some(())
}

/// Checks a category's table against its field rules, for each category's own tests: every item
/// is whole octets, every part leaves room for its FX bit, and every subfield has a rule.
#[cfg(test)]
pub(crate) fn check_table(cat: &Category, rules: &[crate::FieldRule]) {
    fn item(rules: &[crate::FieldRule], it: Item) {
        let ruled = |f: String| {
            let p = format!("/records/0/{f}");
            assert!(crate::fields::rule_for(rules, &p).is_some(), "{p} has no rule");
        };
        let total = |subs: Subs| subs.iter().map(|(_, k)| bits(*k)).sum::<usize>();
        match it {
            Item::Fixed(n, subs) => {
                assert_eq!(total(subs) % 8, 0, "{n}");
                subs.iter().for_each(|(s, _)| ruled(format!("{n}/{s}")));
            }
            Item::Extended(n, parts) => {
                for (e, subs) in parts.iter().enumerate() {
                    assert_eq!(total(subs), 7, "{n} part {e}");
                    subs.iter().for_each(|(s, _)| ruled(format!("{n}/{s}")));
                    ruled(format!("{n}/FX/{e}"));
                }
            }
            Item::Codes(n) => ruled(format!("{n}/codes")),
            Item::Repetitive(n, subs) => {
                assert_eq!(total(subs) % 8, 0, "{n}");
                ruled(format!("{n}/REP"));
                subs.iter().for_each(|(s, _)| ruled(format!("{n}/0/{s}")));
            }
            Item::Compound(n, children) => {
                assert!(children.len() <= 7, "{n}: the last bit is FX");
                ruled(format!("{n}/presence"));
                children.iter().for_each(|c| item(rules, *c));
            }
            Item::Explicit(n) => ["len", "data"].iter().for_each(|s| ruled(format!("{n}/{s}"))),
            Item::Unsupported(_) | Item::SpareFrn => {}
        }
    }
    assert_eq!(cat.uap.len() % 7, 0, "an FSPEC octet holds seven FRNs");
    cat.uap.iter().for_each(|it| item(rules, *it));
}
