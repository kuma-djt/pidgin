//! The TAK egress, offline. The live check against a real TAK Server is the `tak` CI job.

mod common;

use pidgin_adapters::geoid::Geoid;
use pidgin_adapters::tak::{self, Sent, Target};
use pidgin_adapters::{Adapter, Context, by_id, run};
use pidgin_core::Egress;

use common::{adapter_fixtures, context, read, registry};

const TARGET: Target = Target {
    stale_after_s: 60,
    msl_geoid: None,
    track_dimension: None,
    detection_dimension: None,
    detection_range_m: None,
    detection_fov_deg: None,
};

#[test]
fn every_record_ends_in_exactly_one_result_and_every_event_is_one_well_formed_event() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let mut sent = 0;
    for (id, path, _) in adapter_fixtures() {
        let a = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        let src = read(&format!("fixtures/{path}"));
        let results = tak::unit(a, &src, &context(), &reg, &egress, TARGET);
        assert_eq!(results.len(), run(a, &src, &context(), &reg).outcomes.len(), "{path}: one result per record");
        assert_eq!(results, tak::unit(a, &src, &context(), &reg, &egress, TARGET), "{path}: deterministic");
        for r in &results {
            let Sent::Sent { record_id, event } = r else { continue };
            sent += 1;
            // A self-closed <detail/> in the source once came out as a second <detail>.
            for (needle, n) in [("<event ", 1), ("</event>", 1), ("<detail", 1), ("</detail>", 1), ("<__pidgin ", 1)] {
                assert_eq!(event.matches(needle).count(), n, "{path}: {needle} in {event}");
            }
            assert!(event.ends_with("</__pidgin></detail></event>"), "{path}: {event}");
            assert!(event.contains(&format!("record_id='{record_id}'")), "{path}: {event}");
            // TAK Server logs an error for an event with no how, and its federation refuses one.
            assert_eq!(event.matches(" how='").count(), 1, "{path}: {event}");
        }
    }
    assert!(sent > 0, "no fixture reached TAK");
}

/// A ship keeps one UUID and shows its MMSI until its static message is heard, then its name; one
/// whose name is sent blank shows its MMSI again. Class B ships send the name in message 24.
#[test]
fn a_ship_is_named_by_its_latest_static_message_and_keeps_its_uid() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let ais = by_id("ais").expect("adapter");
    let unit = |file: &str| read(&format!("fixtures/adapters/ais/in/{file}.nmea"));
    for (named, position, mmsi, uid, name) in [
        (
            "type5-static-two-fragments",
            "type5-then-type1-named",
            "999000002",
            "2b4fea92-267e-5e18-a410-debedd7c2546",
            "SYNTHETIC TWO",
        ),
        (
            "type24-part-a-class-b-name",
            "type24-then-type18-named",
            "999000011",
            "7fac3938-cc40-5908-a600-d70590c40ea9",
            "SYNTHETIC B",
        ),
    ] {
        let mut ctx = context();
        let shown = |ctx: &Context, callsign: &str| {
            let Sent::Sent { event, .. } = tak::unit(ais, &unit(position), ctx, &reg, &egress, TARGET).remove(0) else {
                panic!("{position} is not sent");
            };
            for part in [
                format!(" uid='{uid}'"),
                format!(" entity_id='ais:{mmsi}'"),
                format!("<contact callsign='{callsign}'/>"),
            ] {
                assert!(event.contains(&part), "{part} in {event}");
            }
        };
        shown(&ctx, &format!("ais:{mmsi}"));
        ctx.read(&unit(named));
        shown(&ctx, name);
        // Another ship's static message, and a class B ship's part B, say nothing of the name.
        ctx.read(&unit("type5-not-available"));
        ctx.read(&unit("type24-part-b"));
        shown(&ctx, name);
    }
}

/// An aircraft's flight number is its callsign without readsb's padding; a blank one is no name.
#[test]
fn an_aircraft_is_named_by_its_flight_number() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let callsigns = |flight: &str| -> String {
        let doc = format!(
            r#"{{"now":1797379200.5,"messages":1,"aircraft":[{{"hex":"a1b2c3"{flight},"lat":47.1,"lon":19.6,"seen_pos":0.5}}]}}"#
        );
        let adsb = by_id("adsb").expect("adapter");
        match tak::unit(adsb, doc.as_bytes(), &context(), &reg, &egress, TARGET).remove(0) {
            Sent::Sent { event, .. } => {
                let (_, rest) = event.split_once("<contact callsign='").expect("a callsign");
                rest.split_once('\'').expect("closed").0.to_owned()
            }
            other => panic!("{flight}: {other:?}"),
        }
    };
    assert_eq!(callsigns(r#","flight":"RUR123  ""#), "RUR123");
    for none in ["", r#","flight":"        ""#, r#","flight":null"#] {
        assert_eq!(callsigns(none), "adsb:a1b2c3", "{none}");
    }
}

#[test]
fn a_partner_the_marking_does_not_name_gets_nothing() {
    let reg = registry();
    let egress = Egress::new("SYL", "RURITANIA", &reg).expect("SYL is a fictional partner");
    for (id, path, _) in adapter_fixtures() {
        let a = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        for r in tak::unit(a, &read(&format!("fixtures/{path}")), &context(), &reg, &egress, TARGET) {
            assert!(matches!(r, Sent::Held { .. } | Sent::Quarantined { .. }), "{path}: {r:?}");
        }
    }
}

/// One CoT event with `detail` as its <detail>, through the TAK egress.
fn cot_with_detail(detail: &str) -> Vec<Sent> {
    cot_event(" how='m-g'", detail)
}

/// One CoT event with `how` (an attribute, or nothing) and `detail`, through the TAK egress.
fn cot_event(how: &str, detail: &str) -> Vec<Sent> {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let src = format!(
        "<event version='2.0' uid='U1' type='a-f-G' time='2026-12-16T00:03:00Z' start='2026-12-16T00:03:00Z' \
         stale='2026-12-16T00:08:00Z'{how}><point lat='46' lon='-0.5' hae='15' ce='1' le='1'/>{detail}</event>"
    );
    let cot: &dyn Adapter = by_id("cot").expect("cot adapter");
    tak::unit(cot, src.as_bytes(), &context(), &reg, &egress, TARGET)
}

#[test]
fn the_tag_goes_inside_a_detail_closed_with_white_space() {
    let results = cot_with_detail("<detail><contact callsign='A'/></detail\n >");
    let [Sent::Sent { event, .. }] = results.as_slice() else {
        panic!("one event sent");
    };
    assert_eq!(event.matches("<detail").count(), 1, "{event}");
    assert!(event.contains("<__pidgin "), "{event}");
    assert!(event.ends_with("</__pidgin></detail\n ></event>"), "{event}");
}

#[test]
fn a_source_already_carrying_pidgin_metadata_is_refused() {
    for detail in ["<detail><__pidgin record_id='old'/></detail>", "<detail><a><__pidgin\n/></a></detail>"] {
        let results = cot_with_detail(detail);
        assert!(matches!(results.as_slice(), [Sent::Refused { .. }]), "{detail}: {results:?}");
    }
    assert!(matches!(cot_with_detail("<detail><__pidgin_x/></detail>").as_slice(), [Sent::Sent { .. }]));
}

#[test]
fn a_cot_source_keeps_its_how_and_one_with_none_gets_the_unknown_one_named_absent() {
    let event = |how| match cot_event(how, "").as_slice() {
        [Sent::Sent { event, .. }] => event.clone(),
        other => panic!("one event sent: {other:?}"),
    };
    let kept = event(" how='h-e'");
    assert!(kept.contains(" how='h-e'") && !kept.contains("absent="), "{kept}");
    let event = event("");
    assert!(event.starts_with("<event how='h-g-i-g-o' "), "{event}");
    assert!(event.contains(" absent='/event/@how'"), "{event}");
}

/// The value of `attr='...'` in the first element `elem` of `event`.
fn attr(event: &str, elem: &str, attr: &str) -> f64 {
    let at = event.find(&format!("<{elem} ")).unwrap_or_else(|| panic!("no <{elem}> in {event}"));
    let rest = &event[at..];
    let start = rest.find(&format!(" {attr}='")).unwrap_or_else(|| panic!("no {attr} in {event}")) + attr.len() + 3;
    rest[start..start + rest[start..].find('\'').expect("closing quote")].parse().expect("a number")
}

#[test]
fn an_msl_altitude_becomes_hae_only_with_a_declared_geoid() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let mavlink = by_id("mavlink").expect("mavlink adapter");
    let src = read("fixtures/adapters/mavlink/in/v2-climbing-north-east.bin");
    let event = |target| match tak::unit(mavlink, &src, &context(), &reg, &egress, target).as_slice() {
        [Sent::Sent { event, .. }] => event.clone(),
        other => panic!("one event sent: {other:?}"),
    };
    let undeclared = event(TARGET);
    assert_eq!(attr(&undeclared, "point", "hae"), 9_999_999.0, "{undeclared}");
    assert!(!undeclared.contains("geoid="), "{undeclared}");

    let declared = event(Target { msl_geoid: Some(Geoid::Egm96), ..TARGET });
    let (lat, lon) = (attr(&declared, "point", "lat"), attr(&declared, "point", "lon"));
    let msl = attr(&declared, "altitude", "value_m");
    assert_eq!(msl, attr(&undeclared, "altitude", "value_m"), "the MSL value is kept: {declared}");
    assert_eq!(attr(&declared, "point", "hae"), msl + Geoid::Egm96.height(lat, lon), "{declared}");
    assert!(declared.contains("reference='MSL' geoid='EGM96'/>"), "{declared}");
}

/// A detection is a marker only when the operator names its battle dimension, a wedge only
/// on a true bearing (or one from the sensor's front plus its true heading) with an error or a
/// declared width, and a circle only with a range, measured or declared.
#[test]
fn a_detection_is_drawn_only_from_what_the_record_and_the_operator_say() {
    let reg = registry();
    let base: serde_json::Value =
        serde_json::from_slice(&read("fixtures/conformance/valid/detection-observation.json")).unwrap();
    let event = |patch: serde_json::Value, target: Target| {
        let mut v = base.clone();
        for (k, p) in patch.as_object().unwrap() {
            let (obj, key) = if k == "space" { (&mut v, k) } else { (&mut v["detection"], k) };
            match p {
                serde_json::Value::Null => drop(obj.as_object_mut().unwrap().remove(key)),
                p => obj[key] = p.clone(),
            }
        }
        tak::event(&pidgin_core::Envelope::from_value(&v, &reg).expect("valid"), target)
    };
    let declared = Target { detection_dimension: Some(tak::Dimension::Air), detection_range_m: Some(800), ..TARGET };
    let located = serde_json::json!({"space": {"datum": "WGS84", "position": {"lat_deg": 21.31, "lon_deg": -157.89}}});
    assert!(event(located.clone(), TARGET).is_err(), "a located detection needs a declared dimension");
    // A radar's own velocity goes with the target, as a track's does.
    let mut moving = located.clone();
    moving["space"]["course"] = serde_json::json!({"value_deg": 271.5, "reference": "true"});
    moving["space"]["speed_mps"] = serde_json::json!(12.25);
    let moving = event(moving, declared).unwrap();
    assert!(moving.contains("<detail><track course='271.5' speed='12.25'/>"), "{moving}");
    assert!(event(located, declared).unwrap().contains("type='a-u-A'"));
    // The example's bearing is from the sensor's front, and its sensor has a true heading: a
    // wedge on the two added, said so.
    let turned = event(serde_json::json!({}), TARGET).unwrap();
    assert!(
        turned.contains("<sensor azimuth='135' fov='6' range='1500'/>") && turned.contains("azimuth='bearing+heading'"),
        "{turned}"
    );
    // With no heading it cannot be turned: a circle at its range, the bearing named.
    let mut sensor = base["detection"]["sensor"].clone();
    sensor.as_object_mut().unwrap().remove("heading");
    let circle = event(serde_json::json!({"sensor": sensor.clone()}), TARGET).unwrap();
    assert!(
        circle.contains("type='u-d-c-c'")
            && circle.contains("major='1500'")
            && circle.contains("not_shown='/detection/bearing'"),
        "{circle}"
    );
    // A magnetic heading turns nothing: TAK's map is drawn from true north.
    sensor["heading"] = serde_json::json!({"value_deg": 90.0, "reference": "magnetic"});
    assert!(event(serde_json::json!({"sensor": sensor}), TARGET).unwrap().contains("type='u-d-c-c'"));
    let true_bearing =
        serde_json::json!({"azimuth_deg": 10.0, "reference": "true", "error": {"value_deg": 2.0, "metric": "1_sigma"}});
    let wedge = event(serde_json::json!({"bearing": true_bearing, "range": null}), declared).unwrap();
    assert!(
        wedge.contains("<sensor azimuth='10' fov='4' range='800'/>") && wedge.contains("length='declared'"),
        "{wedge}"
    );
    assert!(event(serde_json::json!({"bearing": true_bearing, "range": null}), TARGET).is_err(), "no range to draw");
    // A bearing with no error is drawn only as wide as the operator declares, and said so.
    let no_error = serde_json::json!({"azimuth_deg": 10.0, "reference": "true"});
    assert!(event(serde_json::json!({"bearing": no_error}), TARGET).is_err(), "no width to draw");
    let wide = Target { detection_fov_deg: Some(20), ..TARGET };
    let wedge = event(serde_json::json!({"bearing": no_error}), wide).unwrap();
    assert!(
        wedge.contains("<sensor azimuth='10' fov='20' range='1500'/>") && wedge.contains("fov='declared'"),
        "{wedge}"
    );
    // XML cannot hold a control character, even escaped: refused, never a malformed event.
    let nul =
        serde_json::json!({"classes": [{"label": "UAV\u{0}", "taxonomy": "BSI Flex 335 v2.0", "confidence": 0.8}]});
    let refused = event(nul, TARGET).expect_err("refused");
    assert_eq!(refused[0].path, "/detection/classes/0", "{refused:?}");
    let mut v = base.clone();
    v["identity"]["entity_id"] = serde_json::json!("sapient:n\u{0}1:o1");
    let env = pidgin_core::Envelope::from_value(&v, &reg).expect("valid");
    let refused = tak::event(&env, TARGET).expect_err("an XML-unsafe uid is refused");
    assert_eq!(refused[0].path, "/identity/entity_id", "{refused:?}");
}

/// A radar target reaches TAK at the position its declared site gives; a report with no
/// detection, or from a radar with no declared site, is refused with the reason.
#[test]
fn a_radar_target_needs_a_detection_and_a_declared_site() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let target = Target { detection_dimension: Some(tak::Dimension::Air), ..TARGET };
    let unit = |file: &str| {
        let src = read(&format!("fixtures/adapters/cat048/in/{file}.ast"));
        match tak::unit(by_id("cat048").expect("adapter"), &src, &context(), &reg, &egress, target).remove(0) {
            Sent::Sent { event, .. } => Ok(event),
            Sent::Refused { reasons, .. } => Err(reasons[0].path.clone()),
            other => panic!("{file}: {other:?}"),
        }
    };
    let event = unit("track-moving").expect("sent");
    for part in [
        "entity_id='cat048:250/48/77'",
        "<contact callsign='cat048:250/48/77'/>",
        "<track course='",
        "<position derived='range_bearing_to_position'/>",
    ] {
        assert!(event.contains(part), "{part} in {event}");
    }
    assert_eq!(unit("track-end"), Err("/identity/kind".into()));
    assert_eq!(unit("extrapolated"), Err("/identity/kind".into()));
    assert_eq!(unit("radar-without-a-site"), Err("/detection/sensor/position".into()));
}
