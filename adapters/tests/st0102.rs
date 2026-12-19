//! MISB ST 0102 markings on KLV packets: a packet goes on only under the marking it declares,
//! spelled through the operator's table. Item formats follow ST 0102's own examples (classifying
//! country "//AUS", SCI/SHI "BUTTER POPCORN//", caveat "FOUO", releasing "CAN USA"); the scheme
//! is the fictional test registry's, so no real table is committed.

mod common;

use pidgin_adapters::klv::Klv;
use pidgin_adapters::{Adapter, Context, Decoded};
use pidgin_core::{Envelope, Reason};
use serde_json::{Value, json};

use common::registry;

const KEY: [u8; 16] = [0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00];

fn item(tag: u8, value: &[u8]) -> Vec<u8> {
    assert!(tag < 0x80 && value.len() < 0x80);
    [&[tag, value.len() as u8][..], value].concat()
}

/// An ST 0601 packet from platform AF-101 at 2008-10-24T00:13:29.913Z carrying `set` as its
/// Security Local Set.
fn packet(set: &[Vec<u8>]) -> Vec<u8> {
    let time = item(2, &[0x00, 0x04, 0x59, 0xF4, 0xA6, 0xAA, 0x4A, 0xA8]);
    let body = [time, item(4, b"AF-101"), item(48, &set.concat())].concat();
    let mut src = KEY.to_vec();
    src.push((body.len() + 4) as u8);
    src.extend(body);
    src.extend([1, 2]);
    let sum = src.iter().enumerate().fold(0u16, |s, (i, &b)| s.wrapping_add(u16::from(b) << (8 * ((i + 1) % 2))));
    src.extend(sum.to_be_bytes());
    src
}

/// UNCLASSIFIED, ISO 3166 three-letter codes (method 2), classified by RUR, FOUO, releasable to
/// RUR and SYL.
fn marked() -> Vec<Vec<u8>> {
    vec![item(1, &[1]), item(2, &[2]), item(3, b"//RUR"), item(5, b"FOUO"), item(6, b"RUR SYL")]
}

fn applied() -> Value {
    json!({"scheme": "RURITANIA", "level": "OPEN", "dissem": ["NO-PRESS"], "rel_to": ["SYL", "RUR"]})
}

fn table() -> Value {
    json!({
        "scheme": "RURITANIA",
        "coding_method": 2,
        "classifying_countries": ["//RUR"],
        "levels": {"1": "OPEN", "4": "SEALED"},
        "sci_shi": {"BUTTER POPCORN": "PALACE-ONLY"},
        "caveats": {"FOUO": "NO-PRESS"},
        "releasing": {"RUR": "RUR", "SYL": "SYL", "GRS": "GRS"}
    })
}

fn context(marking: Value, table: Option<Value>) -> Context {
    let mut c = json!({"received_at": {"$unknown": true}, "marking": marking});
    if let Some(t) = table {
        c["st0102"] = t;
    }
    Context::from_json(&serde_json::to_vec(&c).unwrap()).expect("context")
}

fn decode(src: &[u8], ctx: &Context) -> Result<Envelope, Vec<Reason>> {
    let [Decoded::Envelope(v)] = &Klv.decode(src, ctx)?[..] else { panic!("one envelope") };
    Ok(Envelope::from_value(v, &registry()).expect("the envelope is valid"))
}

/// The paths of the reasons a packet is quarantined for.
fn quarantined(set: &[Vec<u8>], marking: Value) -> Vec<String> {
    let err = decode(&packet(set), &context(marking, Some(table()))).expect_err("quarantined");
    err.into_iter().map(|r| r.path).collect()
}

#[test]
fn a_packet_goes_on_under_the_marking_it_declares() {
    let mut set = marked();
    set.push(item(7, b"Fictional Classifier")); // Classified By: carried, changes nothing
    let src = packet(&set);
    let env = decode(&src, &context(applied(), Some(table()))).expect("released");
    let got = serde_json::to_value(&env.releasability).unwrap();
    assert_eq!(got["level"], "OPEN");
    assert_eq!(got["dissem"], json!(["NO-PRESS"]));
    assert_eq!(got["rel_to"], json!(["SYL", "RUR"]));
    assert_eq!(
        env.payload.extensions["/48"],
        json!(set.concat().iter().map(|b| format!("{b:02x}")).collect::<String>())
    );
    // Pidgin never writes the set back into a packet.
    let err = Klv.encode(&[env]).expect_err("refused");
    assert_eq!(err[0].path, "/48");
}

#[test]
fn sci_shi_entries_map_one_by_one() {
    let mut set = marked();
    set.push(item(4, b"BUTTER POPCORN//"));
    let mut m = applied();
    m["dissem"] = json!(["PALACE-ONLY", "NO-PRESS"]);
    decode(&packet(&set), &context(m.clone(), Some(table()))).expect("released");
    set.pop();
    set.push(item(4, b"BUTTER POPCORN"));
    assert_eq!(quarantined(&set, m), ["/48/4"]);
}

/// Every ST 0102 level against every ingest level: released only when the table spells the
/// packet's level as exactly the ingest level. Never raised, never lowered.
#[test]
fn a_level_is_never_changed() {
    for byte in 1..=5u8 {
        for level in ["OPEN", "GUARDED", "SEALED", "CROWN"] {
            let mut set = marked();
            set[0] = item(1, &[byte]);
            let mut m = applied();
            m["level"] = level.into();
            let released = decode(&packet(&set), &context(m, Some(table()))).is_ok();
            let spelled = table()["levels"][byte.to_string()] == level;
            assert_eq!(released, spelled, "ST 0102 level {byte}, ingest {level}");
        }
    }
}

#[test]
fn anything_the_table_cannot_spell_exactly_is_quarantined() {
    let with = |tag: u8, value: &[u8]| {
        let mut set: Vec<Vec<u8>> = marked().into_iter().filter(|i| i[0] != tag).collect();
        set.push(item(tag, value));
        set
    };
    let without = |tag: u8| marked().into_iter().filter(|i| i[0] != tag).collect::<Vec<_>>();
    assert_eq!(quarantined(&with(1, &[3]), applied()), ["/48/1"], "a level the table does not list");
    assert_eq!(quarantined(&with(1, &[1, 1]), applied()), ["/48/1"]);
    assert_eq!(quarantined(&without(1), applied()), ["/48/1"]);
    assert_eq!(quarantined(&with(2, &[1]), applied()), ["/48/2"], "codes written another way");
    assert_eq!(quarantined(&without(2), applied()), ["/48/2"]);
    assert_eq!(quarantined(&with(3, b"//SYL"), applied()), ["/48/3"]);
    assert_eq!(quarantined(&without(3), applied()), ["/48/3"]);
    assert_eq!(quarantined(&with(5, b"FOUO/LES"), applied()), ["/48/5"]);
    assert_eq!(quarantined(&with(6, b"RUR BRD"), applied()), ["/48/6"]);
    assert_eq!(quarantined(&with(6, &[0xC4]), applied()), ["/48/6"], "not ASCII");
    assert_eq!(quarantined(&with(15, b"?"), applied()), ["/48/15"], "an item this reader does not know");
    let mut twice = marked();
    twice.push(item(5, b"FOUO"));
    assert_eq!(quarantined(&twice, applied()), ["/48/5"]);
}

#[test]
fn a_packet_marked_differently_from_the_ingest_marking_is_quarantined() {
    // Releasable to fewer than the ingest marking says: going on would widen release.
    let mut wider = applied();
    wider["rel_to"] = json!(["RUR", "SYL", "GRS"]);
    // A control the packet does not carry, a control it carries left off, another scheme.
    let mut extra = applied();
    extra["dissem"] = json!(["NO-PRESS", "PALACE-ONLY"]);
    let mut none = applied();
    none.as_object_mut().unwrap().remove("dissem");
    let mut other = applied();
    other["scheme"] = "SYLDAVIA".into();
    for m in [wider, extra, none, other] {
        assert_eq!(quarantined(&marked(), m.clone()), ["/48"], "{m}");
    }
}

#[test]
fn with_no_table_loaded_a_marked_packet_is_quarantined() {
    let err = decode(&packet(&marked()), &context(applied(), None)).expect_err("quarantined");
    assert_eq!(err[0].path, "/48");
}

/// The UNCLASSIFIED Security Local Set from MISB ST 0902's example, as the `security-set`
/// fixture carries it: classifying country "//USA" in STANAG 1059 three-letter codes (7), object
/// country codes in UTF-16 (13) and ST 0102 version 10 (22). Read with a fictional-scheme table
/// written for it, the set parses and goes on under the marking it declares.
#[test]
fn the_st_0902_example_set_parses() {
    let src = common::read("fixtures/adapters/klv/in/security-set.bin");
    let mut t = table();
    t["coding_method"] = 7.into();
    t["classifying_countries"] = json!(["//USA"]);
    let open = json!({"scheme": "RURITANIA", "level": "OPEN"});
    let env = decode(&src, &context(open.clone(), Some(t.clone()))).expect("released");
    assert_eq!(serde_json::to_value(&env.releasability).unwrap(), open);
    let mut sealed = open;
    sealed["level"] = "SEALED".into();
    assert_eq!(decode(&src, &context(sealed, Some(t))).expect_err("quarantined")[0].path, "/48");
}
