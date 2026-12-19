//! MISB ST 0102 Security Local Set: the classification and release markings a KLV packet
//! carries about itself (ST 0601 tag 48).
//!
//! Pidgin never takes a marking from what a packet says. The operator loads a reviewed table
//! that spells each ST 0102 value in one registry scheme. A packet goes on only when every
//! marking item maps exactly and the result is the marking applied at ingest, so the record is
//! released under the marking the packet itself declares and no other. Everything else is
//! quarantined: no table loaded, a value the table does not list, an item this reader does not
//! know, or a packet marked differently from the ingest marking. The table never changes a level:
//! it only says how the same marking is written in the registry. Real tables are never
//! committed; the tests use a fictional scheme.

use std::collections::{BTreeMap, BTreeSet};

use pidgin_core::{Reason, ReasonCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::build::reason;
use crate::klv::{ber_len, ber_oid};

/// How one registry scheme writes ST 0102 values. Loaded from the ingest context's `st0102`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub scheme: String,
    /// Tag 2: the country coding method the table's country codes are written in.
    pub coding_method: u8,
    /// Tag 3 values accepted as written, such as `//RUR`.
    pub classifying_countries: Vec<String>,
    /// Tag 1, as its decimal value (1 UNCLASSIFIED to 5 TOP SECRET), to a level.
    pub levels: BTreeMap<String, String>,
    /// Tag 4 entries (digraphs, trigraphs or compartment names) to dissemination controls.
    #[serde(default)]
    pub sci_shi: BTreeMap<String, String>,
    /// Tag 5, the whole caveat text, to a dissemination control.
    #[serde(default)]
    pub caveats: BTreeMap<String, String>,
    /// Tag 6 country codes to REL TO codes.
    #[serde(default)]
    pub releasing: BTreeMap<String, String>,
}

const CLASSIFICATION: u64 = 1;
const CODING_METHOD: u64 = 2;
const CLASSIFYING_COUNTRY: u64 = 3;
const SCI_SHI: u64 = 4;
const CAVEATS: u64 = 5;
const RELEASING: u64 = 6;
/// Items that say who classified the data, why, until when, about what, and which version of
/// ST 0102 wrote them. None changes the marking; they stay in the packet's bytes.
const RECORD_ONLY: &[u64] = &[7, 8, 9, 10, 11, 12, 13, 14, 19, 20, 21, 22, 23, 24];

/// Check the Security Local Set `set` (tag 48's value) against the marking applied at ingest.
pub(crate) fn check(set: &[u8], table: Option<&Table>, applied: &Value) -> Result<(), Vec<Reason>> {
    let fail = |code, tag: Option<u64>, detail: String| {
        vec![reason(code, &tag.map_or("/48".into(), |t| format!("/48/{t}")), detail)]
    };
    let Some(table) = table else {
        return Err(fail(
            ReasonCode::NotAllowedValue,
            None,
            "the packet carries its own security markings (MISB ST 0102); with no ST 0102 table loaded, it is not released under another marking".into(),
        ));
    };
    let mut items: BTreeMap<u64, &[u8]> = BTreeMap::new();
    let mut at = 0;
    while at < set.len() {
        let item = ber_oid(set, at).and_then(|(tag, at)| {
            let (len, at) = ber_len(set, at)?;
            Some((tag, set.get(at..at + len)?, at + len))
        });
        let Some((tag, value, next)) = item else {
            return Err(fail(ReasonCode::BadFormat, None, format!("the item at byte {at} runs past the set")));
        };
        if items.insert(tag, value).is_some() {
            return Err(fail(ReasonCode::Duplicate, Some(tag), "the tag appears twice".into()));
        }
        at = next;
    }
    if let Some(&tag) = items.keys().find(|t| !(1..=6).contains(*t) && !RECORD_ONLY.contains(t)) {
        return Err(fail(ReasonCode::NotAllowedValue, Some(tag), "an ST 0102 item this reader does not know".into()));
    }
    let text = |tag| match items.get(&tag) {
        None => Ok(None),
        Some(v) => match std::str::from_utf8(v) {
            Ok(s) if s.is_ascii() => Ok(Some(s)),
            _ => Err(fail(ReasonCode::BadFormat, Some(tag), "not ASCII text".into())),
        },
    };
    let lookup = |tag, map: &BTreeMap<String, String>, key: &str| match map.get(key) {
        Some(v) => Ok(v.clone()),
        None => Err(fail(ReasonCode::NotAllowedValue, Some(tag), format!("{key:?} is not in the ST 0102 table"))),
    };

    let level = match items.get(&CLASSIFICATION).copied() {
        Some(&[b]) => lookup(CLASSIFICATION, &table.levels, &b.to_string())?,
        Some(_) => return Err(fail(ReasonCode::BadFormat, Some(CLASSIFICATION), "one byte".into())),
        None => return Err(fail(ReasonCode::MissingRequired, Some(CLASSIFICATION), "ST 0102 requires it".into())),
    };
    match items.get(&CODING_METHOD).copied() {
        Some(&[b]) if b == table.coding_method => {}
        Some(_) => {
            return Err(fail(
                ReasonCode::NotAllowedValue,
                Some(CODING_METHOD),
                format!("the table's country codes are coding method {}", table.coding_method),
            ));
        }
        None => return Err(fail(ReasonCode::MissingRequired, Some(CODING_METHOD), "ST 0102 requires it".into())),
    }
    match text(CLASSIFYING_COUNTRY)? {
        Some(c) if table.classifying_countries.iter().any(|t| t == c) => {}
        Some(c) => {
            return Err(fail(
                ReasonCode::NotAllowedValue,
                Some(CLASSIFYING_COUNTRY),
                format!("{c:?} is not in the table"),
            ));
        }
        None => return Err(fail(ReasonCode::MissingRequired, Some(CLASSIFYING_COUNTRY), "ST 0102 requires it".into())),
    }
    let mut dissem = BTreeSet::new();
    if let Some(s) = text(SCI_SHI)? {
        // One or more entries, separated by "/", ended with "//".
        let Some(entries) = s.strip_suffix("//").filter(|e| !e.is_empty()) else {
            return Err(fail(ReasonCode::BadFormat, Some(SCI_SHI), "entries end with \"//\"".into()));
        };
        for e in entries.split('/') {
            dissem.insert(lookup(SCI_SHI, &table.sci_shi, e)?);
        }
    }
    if let Some(c) = text(CAVEATS)? {
        dissem.insert(lookup(CAVEATS, &table.caveats, c)?);
    }
    let mut rel_to = BTreeSet::new();
    if let Some(s) = text(RELEASING)? {
        for code in s.split(' ') {
            rel_to.insert(lookup(RELEASING, &table.releasing, code)?);
        }
    }

    let mut packet = json!({"scheme": table.scheme, "level": level});
    if !dissem.is_empty() {
        packet["dissem"] = json!(dissem);
    }
    if !rel_to.is_empty() {
        packet["rel_to"] = json!(rel_to);
    }
    if normalized(applied) != normalized(&packet) {
        return Err(fail(
            ReasonCode::NotAllowedValue,
            None,
            format!(
                "the packet is marked {packet}, the ingest marking is {applied}: Pidgin releases a record only under its own marking"
            ),
        ));
    }
    Ok(())
}

/// A marking with its lists as sets, so order and repeats do not count as a difference.
fn normalized(m: &Value) -> Value {
    let mut m = m.clone();
    for key in ["dissem", "rel_to"] {
        if let Some(list) = m.get(key).and_then(Value::as_array) {
            let set: BTreeSet<String> = list.iter().map(|v| v.to_string()).collect();
            m[key] = json!(set);
        }
    }
    m
}
