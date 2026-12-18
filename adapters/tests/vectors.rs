//! Test vectors worked out by hand from each format's public field tables, independent of the
//! adapters and of the expected reports they wrote. Inputs are built field by field here, and
//! every expected value is computed from the table's scale, not read back from an adapter.

mod common;

use pidgin_adapters::{Decoded, by_id};
use pidgin_core::Outcome;
use serde_json::Value;

use common::{context, registry};

const MPS_PER_KN: f64 = 1852.0 / 3600.0;

/// The one envelope `id` decodes from `src`, after the core accepts it.
fn envelope(id: &str, src: &[u8]) -> Value {
    let decoded = by_id(id).expect("adapter").decode(src, &context()).expect("decodes");
    let [Decoded::Envelope(v)] = &decoded[..] else { panic!("{id}: one envelope, got {decoded:?}") };
    let Outcome::Accepted { envelope, .. } = pidgin_core::admit(&serde_json::to_vec(v).unwrap(), &registry()) else {
        panic!("{id}: the core rejects the envelope");
    };
    serde_json::to_value(envelope).unwrap()
}

fn close(got: &Value, want: f64) {
    let got = got.as_f64().unwrap_or_else(|| panic!("{got} is not a number"));
    assert!((got - want).abs() <= 1e-9 * want.abs().max(1.0), "got {got}, want {want}");
}

/// AIS position report, type 1: ITU-R M.1371-5 Annex 8, Table 45, armored as in IEC 61162-1
/// (six bits per character, value + 48, + 8 more above 39; checksum is the XOR of the body).
#[test]
fn ais_type_1_from_the_itu_field_table() {
    let fields: [(u64, u32); 16] = [
        (1, 6),                                     // message type
        (0, 2),                                     // repeat indicator
        (999_000_002, 30),                          // MMSI (MID 999 is not allocated)
        (0, 4),                                     // navigational status: under way using engine
        (0x80, 8),                                  // rate of turn: -128, not available
        (123, 10),                                  // SOG 12.3 kn, 1/10 kn
        (1, 1),                                     // position accuracy
        ((-73_350_000i64 as u64) & 0xFFF_FFFF, 28), // longitude -122.25 deg, 1/10000 min
        (22_500_000, 27),                           // latitude 37.5 deg, 1/10000 min
        (1800, 12),                                 // COG 180.0 deg, 1/10 deg
        (180, 9),                                   // true heading
        (15, 6),                                    // time stamp, second
        (0, 2),                                     // manoeuvre indicator
        (0, 3),                                     // spare
        (0, 1),                                     // RAIM
        (0, 19),                                    // radio status
    ];
    let mut bits = String::new();
    for (v, n) in fields {
        bits.push_str(&format!("{v:0width$b}", width = n as usize));
    }
    assert_eq!(bits.len(), 168);
    let payload: String = bits
        .as_bytes()
        .chunks(6)
        .map(|c| {
            let v = u8::from_str_radix(std::str::from_utf8(c).unwrap(), 2).unwrap() + 48;
            char::from(if v > 87 { v + 8 } else { v })
        })
        .collect();
    let body = format!("AIVDM,1,1,,A,{payload},0");
    let sum = body.bytes().fold(0u8, |a, b| a ^ b);
    let env = envelope("ais", format!("!{body}*{sum:02X}\r\n").as_bytes());

    assert_eq!(env["identity"]["crosswalk"][0]["native_id"], "999000002");
    close(&env["space"]["position"]["lat_deg"], 37.5);
    close(&env["space"]["position"]["lon_deg"], -122.25);
    close(&env["space"]["course"]["value_deg"], 180.0);
    close(&env["space"]["speed_mps"], 12.3 * MPS_PER_KN);
}

/// ASTERIX CAT062 data block, one record: EUROCONTROL CAT062 specification, UAP and item
/// layouts. Every octet is written out with the value it carries.
#[test]
fn cat062_record_from_the_eurocontrol_item_layouts() {
    #[rustfmt::skip]
    let src: Vec<u8> = vec![
        62, 0x00, 28,           // CAT 062, LEN 28 octets
        0b1001_1011,            // FSPEC: FRN 1 (010), 4 (070), 5 (105), 7 (185), FX
        0b0000_1101,            //        FRN 12 (040), 13 (080), FX
        0b0001_0000,            //        FRN 18 (130)
        1, 2,                   // I062/010 SAC 1, SIC 2
        0x07, 0x08, 0x00,       // I062/070 3600 s * 128 = 460800
        0x00, 0x80, 0x00, 0x00, // I062/105 latitude 45 deg = 2^23 LSB of 180/2^25 deg
        0xFF, 0x00, 0x00, 0x00, // I062/105 longitude -90 deg = -2^24 LSB
        0x00, 40, 0x00, 0,      // I062/185 Vx 40 * 0.25 = 10 m/s east, Vy 0
        0x00, 7,                // I062/040 track number 7
        0x00,                   // I062/080 first octet, no extension
        0x00, 160,              // I062/130 160 * 6.25 ft = 1000 ft
    ];
    assert_eq!(src.len(), 28);
    let env = envelope("cat062", &src);

    assert_eq!(env["identity"]["entity_id"], "cat062:1/2/7");
    close(&env["space"]["position"]["lat_deg"], 45.0);
    close(&env["space"]["position"]["lon_deg"], -90.0);
    close(&env["space"]["altitude"]["value_m"], 1000.0 * 0.3048);
    assert_eq!(env["space"]["altitude"]["reference"], "HAE");
    close(&env["space"]["speed_mps"], 10.0);
    close(&env["space"]["course"]["value_deg"], 90.0);
}

/// readsb aircraft.json (README-json.md): alt_geom in feet, gs in knots, track in degrees.
#[test]
fn adsb_aircraft_from_the_readsb_field_list() {
    let src = br#"{"now":1797379200.0,"messages":1,"aircraft":[
{"hex":"abc004","lat":51.5,"lon":-0.125,"alt_geom":1000,"gs":250,"track":90.5,"seen_pos":0.5}
]}"#;
    let env = envelope("adsb", src);

    assert_eq!(env["identity"]["crosswalk"][0]["native_id"], "abc004");
    close(&env["space"]["position"]["lat_deg"], 51.5);
    close(&env["space"]["position"]["lon_deg"], -0.125);
    close(&env["space"]["altitude"]["value_m"], 1000.0 * 0.3048);
    close(&env["space"]["speed_mps"], 250.0 * MPS_PER_KN);
    close(&env["space"]["course"]["value_deg"], 90.5);
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"s": 1797379199, "ns": 500_000_000}));
}

/// Cursor on Target event (MITRE CoT schema; ATAK-CIV CotEvent): hae in m HAE, track speed in
/// m/s, course in degrees true.
#[test]
fn cot_event_from_the_cot_schema() {
    let src = b"<event version='2.0' uid='RUR-VEC-1' type='a-f-G' time='2026-12-16T00:00:00Z' \
start='2026-12-16T00:00:00Z' stale='2026-12-16T00:05:00Z' how='m-g'><point lat='-33.25' lon='151.5' \
hae='12.5' ce='9.5' le='3.0' /><detail><track course='45.0' speed='7.25'/></detail></event>";
    let env = envelope("cot", src);

    assert_eq!(env["identity"]["crosswalk"][0]["native_id"], "RUR-VEC-1");
    close(&env["space"]["position"]["lat_deg"], -33.25);
    close(&env["space"]["position"]["lon_deg"], 151.5);
    close(&env["space"]["altitude"]["value_m"], 12.5);
    close(&env["space"]["speed_mps"], 7.25);
    close(&env["space"]["course"]["value_deg"], 45.0);
    // 2026-12-16T00:00:00Z: 20,803 days after 1970-01-01, times 86,400 s.
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"s": 20_803 * 86_400, "ns": 0}));
}
