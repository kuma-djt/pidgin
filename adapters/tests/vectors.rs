//! Test vectors worked out by hand from each format's public field tables, independent of the
//! adapters and of the expected reports they wrote. Inputs are built field by field here, and
//! every expected value is computed from the table's scale, not read back from an adapter.

mod common;

use pidgin_adapters::{Decoded, by_id};
use pidgin_core::{Envelope, Outcome};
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

/// ASTERIX CAT048 data block, one record: EUROCONTROL CAT048 specification, UAP and item
/// layouts. The radar is SAC 250, SIC 48, declared at 36.5, -20.25 in the test context, and the
/// target's position is GeographicLib's geodesic Direct from there, 37 040 m due east.
#[test]
fn cat048_record_from_the_eurocontrol_item_layouts() {
    #[rustfmt::skip]
    let src: Vec<u8> = vec![
        48, 0x00, 24,           // CAT 048, LEN 24 octets
        0b1111_0001,            // FSPEC: FRN 1 (010), 2 (140), 3 (020), 4 (040), FX
        0b0001_0101,            //        FRN 11 (161), 13 (200), FX
        0b0000_1000,            //        FRN 19 (110)
        250, 48,                // I048/010 SAC 250, SIC 48
        0x07, 0x08, 0x00,       // I048/140 3600 s * 128 = 460800
        0b0010_0000,            // I048/020 TYP 1, single PSR detection
        0x14, 0x00,             // I048/040 RHO 20 NM * 256 = 5120
        0x40, 0x00,             //          THETA 90 deg = 2^14 LSB of 360/2^16 deg
        0x00, 7,                // I048/161 track number 7
        0x04, 0x00,             // I048/200 groundspeed 2^10 * 2^-14 = 1/16 NM/s
        0x80, 0x00,             //          heading 180 deg
        0x01, 0x90,             // I048/110 400 * 25 ft = 10000 ft
    ];
    let env = envelope("cat048", &src);

    assert_eq!(env["identity"]["entity_id"], "cat048:250/48/7");
    assert_eq!(env["detection"]["sensor"]["id"], "cat048:250/48");
    close(&env["detection"]["bearing"]["azimuth_deg"], 90.0);
    assert_eq!(env["detection"]["bearing"]["reference"], "true");
    close(&env["detection"]["range"]["value_m"], 20.0 * 1852.0);
    close(&env["space"]["position"]["lat_deg"], 36.499283675277965);
    close(&env["space"]["position"]["lon_deg"], -19.836568617505286);
    close(&env["space"]["altitude"]["value_m"], 10_000.0 * 0.3048);
    assert_eq!(env["space"]["altitude"]["reference"], "MSL");
    close(&env["space"]["speed_mps"], 1852.0 / 16.0);
    close(&env["space"]["course"]["value_deg"], 180.0);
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

/// MAVLink 1 GLOBAL_POSITION_INT (#33), from the MAVLink serialization guide and common message
/// set: little-endian fields in wire order, lat and lon in degE7, alt in mm above MSL, vx (north)
/// and vy (east) in cm/s, and the CRC-16/MCRF4XX of the frame after the magic byte, then
/// CRC_EXTRA 104, worked here independently of the adapter.
#[test]
fn mavlink_global_position_int_from_the_message_definition() {
    let mut payload = Vec::new();
    payload.extend(5_000u32.to_le_bytes()); // time_boot_ms
    payload.extend(515_000_000i32.to_le_bytes()); // lat: 51.5 degrees
    payload.extend((-1_250_000i32).to_le_bytes()); // lon: -0.125 degrees
    payload.extend(123_456i32.to_le_bytes()); // alt: 123.456 m MSL
    payload.extend(10_000i32.to_le_bytes()); // relative_alt
    payload.extend(0i16.to_le_bytes()); // vx: 0 north
    payload.extend((-250i16).to_le_bytes()); // vy: 2.5 m/s west
    payload.extend(0i16.to_le_bytes()); // vz
    payload.extend(27_000u16.to_le_bytes()); // hdg: 270 degrees
    let mut src = vec![0xFE, 28, 7, 5, 1, 33];
    src.extend(payload);
    let crc = src[1..].iter().chain([&104u8]).fold(0xFFFFu16, |crc, &b| {
        let t = b ^ (crc & 0xFF) as u8;
        let t = t ^ (t << 4);
        (crc >> 8) ^ (u16::from(t) << 8) ^ (u16::from(t) << 3) ^ (u16::from(t) >> 4)
    });
    src.extend(crc.to_le_bytes());
    let env = envelope("mavlink", &src);

    assert_eq!(env["identity"]["entity_id"], "mavlink:5");
    close(&env["space"]["position"]["lat_deg"], 51.5);
    close(&env["space"]["position"]["lon_deg"], -0.125);
    close(&env["space"]["altitude"]["value_m"], 123.456);
    assert_eq!(env["space"]["altitude"]["reference"], "MSL");
    close(&env["space"]["speed_mps"], 2.5);
    close(&env["space"]["course"]["value_deg"], 270.0);
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"$unknown": true}));
}

/// ST 0601's running 16-bit checksum, even bytes as the high byte, worked here independently of
/// the adapter.
fn klv_checksum(bytes: &[u8]) -> u16 {
    bytes
        .iter()
        .enumerate()
        .fold(0u16, |s, (i, &b)| s.wrapping_add(if i % 2 == 0 { u16::from(b) << 8 } else { u16::from(b) }))
}

/// MISB ST 0601: item examples from the standard's own tables (as klvdata's tests quote them,
/// ST 0601.9 and ST 0601.11 section 8), framed here; the checksum is checked on klvdata's
/// published packets.
#[test]
fn klv_packets_from_the_misb_examples() {
    let items: &[&[u8]] = &[
        &[0x02, 0x08, 0x00, 0x04, 0x59, 0xF4, 0xA6, 0xAA, 0x4A, 0xA8], // 2008-10-24T00:13:29.913Z
        b"\x04\x06AF-101",                                             // Platform Tail Number
        &[0x0D, 0x04, 0x55, 0x95, 0xB6, 0x6D],                         // latitude 60.1768229669783
        &[0x0E, 0x04, 0x5B, 0x53, 0x60, 0xC4],                         // longitude 128.426759042045
        &[0x0F, 0x02, 0xC2, 0x21],                                     // true altitude 14190.72 m MSL
        &[0x4F, 0x02, 0x80, 0x01],                                     // north velocity -327 m/s
        &[0x50, 0x02, 0x80, 0x01],                                     // east velocity -327 m/s
    ];
    let body: Vec<u8> = items.concat();
    let mut src = vec![0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00];
    src.push((body.len() + 4) as u8);
    src.extend(body);
    src.extend([0x01, 0x02]);
    src.extend(klv_checksum(&src).to_be_bytes());
    let env = envelope("klv", &src);

    assert_eq!(env["identity"]["entity_id"], "klv:tail:AF-101");
    close(&env["space"]["position"]["lat_deg"], 60.1768229669783);
    close(&env["space"]["position"]["lon_deg"], 128.426759042045);
    // The standard gives the altitude to the centimetre.
    assert!((env["space"]["altitude"]["value_m"].as_f64().unwrap() - 14_190.72).abs() < 0.005);
    assert_eq!(env["space"]["altitude"]["reference"], "MSL");
    close(&env["space"]["speed_mps"], 327.0 * std::f64::consts::SQRT_2);
    close(&env["space"]["course"]["value_deg"], 225.0);
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"s": 1_224_807_209u64, "ns": 913_000_000u32}));

    // klvdata's published packets. The dynamic-only one carries checksum 0xC850, which the sum
    // above gives. The dynamic-constant one carries 0xAA43, the checksum MISB ST 0902 gives for
    // its example, but holds more items than that example, so its sum is 0x3E1E: the adapter
    // finds it corrupt.
    let sample = common::read("fixtures/public/klv/klvdata-dynamic-only.bin");
    let (body, sum) = sample.split_at(sample.len() - 2);
    assert_eq!((klv_checksum(body), sum), (0xC850, &[0xC8, 0x50][..]));
    let sample = common::read("fixtures/public/klv/klvdata-dynamic-constant.bin");
    assert_eq!(klv_checksum(&sample[..sample.len() - 2]), 0x3E1E);
    let quarantined = |name: &str| {
        let src = common::read(&format!("fixtures/public/klv/{name}.bin"));
        let reasons = by_id("klv").unwrap().decode(&src, &context()).expect_err("quarantined");
        reasons.iter().map(|r| r.path.clone()).collect::<Vec<_>>()
    };
    assert_eq!(quarantined("klvdata-dynamic-constant"), ["/1"]);
    assert_eq!(quarantined("klvdata-dynamic-only"), ["/4"]);
}

/// A packet with both altitudes, framed by hand from the MISB example values. The record takes
/// the ellipsoid height (75) and carries the MSL one (15), which must not stand in for it.
#[test]
fn klv_altitude_taken_out_does_not_come_back() {
    let packet = |items: &[&[u8]]| {
        let body = items.concat();
        let mut p =
            vec![0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00];
        p.push((body.len() + 4) as u8);
        p.extend(body);
        p.extend([0x01, 0x02]);
        p.extend(klv_checksum(&p).to_be_bytes());
        p
    };
    let tail = b"\x04\x06AF-101";
    let src = packet(&[tail, &[0x0F, 0x02, 0xC2, 0x21], &[0x4B, 0x02, 0xC2, 0x21]]);
    let mut env = envelope("klv", &src);
    let encode = |v: &Value| by_id("klv").unwrap().encode(&[Envelope::from_value(v, &registry()).expect("valid")]);
    assert_eq!(encode(&env).expect("unchanged encodes"), src);

    env["space"].as_object_mut().expect("space").remove("altitude");
    assert_eq!(encode(&env).expect_err("/15 is still carried")[0].path, "/space/altitude");
    env["payload"].as_object_mut().expect("payload").remove("extensions");
    assert_eq!(encode(&env).expect("neither altitude"), packet(&[tail]));
}

/// Published examples: each source's own test suite asserts these values. The files, their
/// links and licenses are in fixtures/manifest.json.
#[test]
fn ais_examples_from_the_pyais_tests() {
    let src = common::read("fixtures/public/ais/pyais-type-1-a.nmea");
    let e = envelope("ais", &src);
    assert_eq!(e["identity"]["entity_id"], "ais:366053209");
    // pyais gives degrees to 6 places.
    assert!((e["space"]["position"]["lat_deg"].as_f64().unwrap() - 37.802118).abs() < 5e-7);
    assert!((e["space"]["position"]["lon_deg"].as_f64().unwrap() + 122.341618).abs() < 5e-7);
    close(&e["space"]["course"]["value_deg"], 219.3);
    close(&e["space"]["speed_mps"], 0.0);

    let e = envelope("ais", &common::read("fixtures/public/ais/pyais-type-1-c.nmea"));
    assert_eq!(e["identity"]["entity_id"], "ais:538090443");
    close(&e["space"]["course"]["value_deg"], 87.0);
    close(&e["space"]["speed_mps"], 10.9 * MPS_PER_KN);

    for name in ["pyais-type-1-a", "pyais-type-1-c"] {
        let src = common::read(&format!("fixtures/public/ais/{name}.nmea"));
        let rt = pidgin_adapters::run(by_id("ais").unwrap(), &src, &context(), &registry()).round_trip;
        assert!(rt.is_some_and(|rt| rt.byte_exact), "{name}: round trip");
    }
}

#[test]
fn cot_example_from_the_takproto_tests() {
    let src = common::read("fixtures/public/cot/takproto-event.xml");
    let e = envelope("cot", &src);
    assert_eq!(e["identity"]["entity_id"], "cot:aa0b0312-b5cd-4c2c-bbbc-9c4c70216261");
    close(&e["space"]["position"]["lat_deg"], 43.97957317);
    close(&e["space"]["position"]["lon_deg"], -66.07737696);
    close(&e["space"]["altitude"]["value_m"], 26.767999);
    // 2020-02-08T18:10:44.000Z: 18_300 days after 1970-01-01, then 18:10:44.
    assert_eq!(e["time"]["observed_at"]["s"], 18_300 * 86_400 + 18 * 3600 + 10 * 60 + 44);
    // Every field comes back; the whitespace before <event> does not (named in the report).
    let rt = pidgin_adapters::run(by_id("cot").unwrap(), &src, &context(), &registry()).round_trip.expect("accepted");
    assert_eq!(rt.fields_recovered, rt.fields_total);
}

/// A MeshCore repeater's advertisement heard over the air (meshcore-decoder's README and
/// tests/advert.test.ts, MIT): its expected values are that decoder's, written independently of
/// this adapter. Timestamp 0x68CE7CF6 is 1758455660 s, 2025-09-21T11:54:20Z.
#[test]
fn meshcore_advert_heard_over_the_air() {
    let src = common::read("fixtures/public/meshcore/meshcore-decoder-readme-advert.bin");
    let env = envelope("meshcore", &src);

    let key = "7e7662676f7f0850a8a355baafbfc1eb7b4174c340442d7d7161c9474a2c9400";
    assert_eq!(env["identity"]["entity_id"], format!("meshcore:{key}"));
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"s": 1_758_455_660_u64, "ns": 0}));
    close(&env["space"]["position"]["lat_deg"], 47.543968);
    close(&env["space"]["position"]["lon_deg"], -122.108616);
    let ext = &env["payload"]["extensions"];
    assert_eq!(ext["/app_data/name"], "WW7STR/PugetMesh Cougar");
    assert_eq!(ext["/app_data/flags"], 0x92, "repeater, location, name");
    assert_eq!(ext["/route_type"], 1, "flood");
}

/// The same advertisement with its latitude moved one step (a millionth of a degree) after
/// decoding: its signature no longer covers it, so encoding refuses it where it would otherwise
/// write a packet every MeshCore node drops.
#[test]
fn meshcore_refuses_to_encode_a_moved_position_under_the_old_signature() {
    let src = common::read("fixtures/public/meshcore/meshcore-decoder-readme-advert.bin");
    let mut env = envelope("meshcore", &src);
    let adapter = by_id("meshcore").expect("adapter");
    let encode = |v: &Value| adapter.encode(&[Envelope::from_value(v, &registry()).expect("valid")]);
    assert_eq!(encode(&env).expect("unchanged encodes"), src);
    env["space"]["position"]["lat_deg"] = Value::from(47.543969);
    let reasons = encode(&env).expect_err("moved position refused");
    assert_eq!(reasons[0].path, "/signature");
}

/// A Meshtastic position written by its own schema (ci/meshtastic/fixtures.py), its values worked
/// by hand from the wire bytes: `from` 10 52 55 52 is 0x52555210; latitude_i da 96 d0 eb is
/// -338651430 x 1e-7; altitude 3a is 58 m; ground_speed 36 is 54 km/h = 15 m/s; ground_track
/// f0 a7 85 0d is 112 + 39 x 2^7 + 5 x 2^14 + 13 x 2^21 = 27350000 x 1e-5 degree. It has a send
/// time (field 4) and no fix time (field 7), so the time of the position is unknown.
#[test]
fn meshtastic_position_worked_by_hand_from_the_wire_bytes() {
    let env = envelope("meshtastic", &common::read("fixtures/adapters/meshtastic/in/vehicle-moving.bin"));
    assert_eq!(env["identity"]["entity_id"], "meshtastic:!52555210");
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"$unknown": true}));
    close(&env["space"]["position"]["lat_deg"], -33.865143);
    close(&env["space"]["position"]["lon_deg"], 151.2099);
    assert_eq!(env["space"]["altitude"], serde_json::json!({"value_m": 58.0, "reference": "MSL"}));
    close(&env["space"]["speed_mps"], 15.0);
    close(&env["space"]["course"]["value_deg"], 273.5);
    assert_eq!(env["payload"]["extensions"]["/packet/decoded/payload/time"], 1_797_638_400);
}

/// A Meshtastic message laid out byte by byte here from the schema's field numbers: a fix time
/// (field 7), an altitude above the ellipsoid of -3 m (field 9, zigzag 05), and a speed and track
/// of 0, which the firmware also sends with no measurement.
#[test]
fn meshtastic_message_laid_out_by_hand() {
    let position = b"\x0d\x01\0\0\0\x15\xff\xff\xff\xff\x3d\x00\xc9\x25\x6b\x48\x05\x78\x00\x80\x01\x00";
    let src = [&b"\x0a\x21\x0d\x10\0\0\0\x22\x1a\x08\x03\x12\x16"[..], position].concat();
    let env = envelope("meshtastic", &src);
    assert_eq!(env["identity"]["crosswalk"][0]["native_id"], "!00000010");
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"s": 1_797_638_400_u64, "ns": 0}));
    close(&env["space"]["position"]["lat_deg"], 1e-7);
    close(&env["space"]["position"]["lon_deg"], -1e-7);
    assert_eq!(env["space"]["altitude"], serde_json::json!({"value_m": -3.0, "reference": "HAE"}));
    assert_eq!(env["space"]["speed_mps"], serde_json::json!({"$unknown": true}));
    assert_eq!(env["space"]["course"], serde_json::json!({"$unknown": true}));
}

/// An edited envelope encodes as edited, and a value Meshtastic would read as something else (a
/// speed, a course or a position of 0 as unknown) or cannot hold is refused at its place.
#[test]
fn meshtastic_encodes_the_envelope_or_refuses() {
    let src = common::read("fixtures/adapters/meshtastic/in/fix-time-hae-signed.bin");
    let adapter = by_id("meshtastic").expect("adapter");
    let env = envelope("meshtastic", &src);
    let encode = |v: &Value| adapter.encode(&[Envelope::from_value(v, &registry()).expect("valid")]);
    let with = |pointer: &str, value: Value| {
        let mut v = env.clone();
        *v.pointer_mut(pointer).expect(pointer) = value;
        encode(&v)
    };
    assert_eq!(encode(&env).expect("unchanged encodes"), src);

    let faster = with("/space/speed_mps", Value::from(20.0)).expect("encodes");
    close(&envelope("meshtastic", &faster)["space"]["speed_mps"], 20.0);
    // The fixture's timestamp_millis_adjust is 250, so only a time at .25 s has a whole timestamp.
    let later = serde_json::json!({"s": 1_797_638_500_u64, "ns": 250_000_000});
    let back = envelope("meshtastic", &with("/time/observed_at", later.clone()).expect("encodes"));
    assert_eq!(back["time"]["observed_at"], later);

    for (pointer, value, at) in [
        ("/space/speed_mps", Value::from(0.1), "/space/speed_mps"),
        ("/space/course/value_deg", Value::from(0.0), "/space/course"),
        ("/space/course/reference", Value::from("magnetic"), "/space/course/reference"),
        ("/space/position", serde_json::json!({"lat_deg": 0.0, "lon_deg": 0.0}), "/space/position"),
        ("/space/altitude/reference", serde_json::json!({"$unknown": true}), "/space/altitude/reference"),
        ("/time/observed_at", serde_json::json!({"s": 1_797_638_500_u64, "ns": 0}), "/time/observed_at"),
        ("/identity/crosswalk/0/native_id", Value::from("52555211"), "/identity/crosswalk"),
    ] {
        let reasons = with(pointer, value).expect_err(pointer);
        assert_eq!(reasons[0].path, at);
    }

    // Its MSL altitude is an extension, which must not stand in for the HAE one taken out.
    let mut env = envelope("meshtastic", &common::read("fixtures/adapters/meshtastic/in/both-altitudes.bin"));
    env["space"]["altitude"] = serde_json::json!({"$unknown": true});
    assert_eq!(encode(&env).expect_err("unknown")[0].path, "/space/altitude");
    env["space"].as_object_mut().expect("space").remove("altitude");
    assert_eq!(encode(&env).expect_err("removed")[0].path, "/space/altitude");
}

/// A Remote ID message pack from OpenDroneID's encoder (ci/remoteid/fixtures.c), its values worked
/// by hand from the layouts in opendroneid.h. Header f2 19 02: pack (0xF), version 2, 25-byte
/// messages, 2 of them. Location byte 1 is 0x22: airborne (2), east-west flag set, speed steps of
/// 0.25; direction byte 35 + 180 = 215 degrees; speed byte 49 x 0.25 = 12.25 m/s; latitude bytes
/// 9e fe eb ea, little-endian 0xeaebfe9e = -353632610 x 1e-7; geodetic altitude 3241 x 0.5 - 1000
/// = 620.5 m; timestamp 10 tenths = 1.0 s past the hour, and the context's pack arrived
/// 1797379201.5 s, 1.5 s past one.
#[test]
fn remoteid_pack_worked_by_hand_from_the_message_layout() {
    let src = common::read("fixtures/adapters/remoteid/in/serial-in-flight.bin");
    let env = envelope("remoteid", &src);
    assert_eq!(env["identity"]["entity_id"], "remoteid:serial:1596F3ABC0000001");
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"s": 1_797_379_201_u64, "ns": 0}));
    close(&env["space"]["position"]["lat_deg"], -35.363261);
    close(&env["space"]["position"]["lon_deg"], 149.16523);
    close(&env["space"]["altitude"]["value_m"], 620.5);
    assert_eq!(env["space"]["altitude"]["reference"], "HAE");
    close(&env["space"]["course"]["value_deg"], 215.0);
    close(&env["space"]["speed_mps"], 12.25);
    let ext = &env["payload"]["extensions"];
    assert_eq!(ext["/messages/1/location/direction"], 35);
    assert_eq!(ext["/messages/1/location/ew_direction"], 1);
    assert_eq!(ext["/messages/1/location/status"], 2, "airborne");
}

/// An edited envelope encodes as edited: the ID, the time and the speed written are the
/// envelope's, never the source bytes kept in its extensions.
#[test]
fn remoteid_encodes_the_envelope_not_the_old_bytes() {
    let src = common::read("fixtures/adapters/remoteid/in/serial-in-flight.bin");
    let adapter = by_id("remoteid").expect("adapter");
    let mut env = envelope("remoteid", &src);
    let encode = |v: &Value| adapter.encode(&[Envelope::from_value(v, &registry()).expect("valid")]);
    assert_eq!(encode(&env).expect("unchanged encodes"), src);

    env["identity"]["crosswalk"][0]["native_id"] = Value::from("1596F3ABC0000002");
    env["identity"]["entity_id"] = Value::from("remoteid:serial:1596F3ABC0000002");
    env["time"]["observed_at"] = serde_json::json!({"s": 1_797_379_201_u64, "ns": 300_000_000});
    env["space"]["speed_mps"] = Value::from(80.25);
    let back = envelope("remoteid", &encode(&env).expect("edited encodes"));
    assert_eq!(back["identity"]["entity_id"], "remoteid:serial:1596F3ABC0000002");
    assert_eq!(back["time"]["observed_at"], env["time"]["observed_at"]);
    close(&back["space"]["speed_mps"], 80.25);

    // Remote ID holds tenths of a second after the hour, no finer, and no hour of its own.
    env["time"]["observed_at"] = serde_json::json!({"s": 1_797_379_201_u64, "ns": 350_000_000});
    assert_eq!(encode(&env).expect_err("off the tenth")[0].path, "/time/observed_at");
    env["time"]["observed_at"] = serde_json::json!({"s": 1_797_379_201_u64 - 7200, "ns": 0});
    assert_eq!(encode(&env).expect_err("two hours back")[0].path, "/time/observed_at");
}

/// Review findings on PR 28: the Basic ID is never one the pack would read as no ID; a pack that would lose its
/// Location is refused; and a timestamp of 36000 (the full hour) comes back as 36000, not as
/// the 0 that names the same instant.
#[test]
fn remoteid_keeps_its_own_id_and_an_hour_end_timestamp() {
    let mut src = common::read("fixtures/adapters/remoteid/in/serial-in-flight.bin");
    let adapter = by_id("remoteid").expect("adapter");
    let encode = |v: &Value| adapter.encode(&[Envelope::from_value(v, &registry()).expect("valid")]);

    // A binary ID of all zeros is no ID: the pack would not name the drone (Codex on PR 28).
    let session = common::read("fixtures/adapters/remoteid/in/session-id-all-unknown.bin");
    let mut env = envelope("remoteid", &session);
    env["identity"]["crosswalk"][0]["native_id"] = Value::from("0".repeat(40));
    assert_eq!(encode(&env).expect_err("all-zero ID")[0].path, "/identity/crosswalk");

    // Without the Location's message metadata the pack would lose the position (Codex on PR 28).
    let mut env = envelope("remoteid", &src);
    env["payload"]["extensions"].as_object_mut().unwrap().remove("/messages/1/version");
    assert_eq!(encode(&env).expect_err("no Location")[0].path, "/messages");

    // Location timestamp bytes 21-22 of the second message: 36000 = 0x8ca0, little-endian.
    src[3 + 25 + 21..3 + 25 + 23].copy_from_slice(&36_000u16.to_le_bytes());
    let env = envelope("remoteid", &src);
    assert_eq!(env["time"]["observed_at"], serde_json::json!({"s": 1_797_379_200_u64, "ns": 0}));
    assert_eq!(encode(&env).expect("encodes"), src);
}
