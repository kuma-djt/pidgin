//! A saved mapping run on JSON: what it makes of each value, and what it refuses.

mod common;

use pidgin_adapters::mapped::{Mapped, leaves, shape};
use pidgin_adapters::tak::{self, Sent, Target};
use pidgin_adapters::{Adapter, Decoded, run};
use pidgin_core::{Egress, Envelope, Outcome, Reason, Tri};
use serde_json::{Value, json};

use common::{context, registry};

fn field(target: &str, source: &[&str], declared: Value, transforms: Value) -> Value {
    json!({"target": target, "source": source, "declared": declared, "transforms": transforms,
           "hypotheses": [], "evidence": [], "status": "declared"})
}

/// A mapping for messages like `like`.
fn mapping(like: &Value, fields: Value, passthrough: Value) -> Value {
    json!({
        "declaration_version": "0.1.0",
        "mapping": {"id": "unseen-to-pidgin", "version": 1},
        "source": {"system": "unseen", "format": "JSON", "tracks": "ground", "schema_hash": shape(&leaves(like))},
        "target": {"spec_version": "0.2.0"},
        "default_marking": context().marking,
        "fields": fields,
        "passthrough": passthrough,
    })
}

fn load(mapping: &Value) -> Result<Mapped, Vec<Reason>> {
    Mapped::from_json(mapping.to_string().as_bytes(), &registry())
}

fn decode(mapping: &Value, message: &Value) -> Result<Envelope, Vec<Reason>> {
    let mapped = load(mapping).expect("a good mapping");
    let units = mapped.decode(message.to_string().as_bytes(), &context())?;
    let [Decoded::Envelope(env)] = &units[..] else { panic!("one record a message") };
    Envelope::from_value(env, &registry())
}

fn like() -> Value {
    json!({"id": 41, "kind": "car", "ll": [8.5, 47.3], "h": "h=100", "k": 10.0, "c": 3.0, "n": 3, "e": -4,
           "at": 1_797_379_200_250_u64})
}

fn everything() -> Value {
    let (deg, unknown) = ("deg", "unknown");
    let fields = json!([
        field("identity.native_id", &["/kind", "/id"], json!({}), json!([{"op": "join", "separator": "-"}])),
        field("identity.kind", &["/kind"], json!({}), json!([{"op": "lookup", "table": {"car": "track"}}])),
        field("time.observed_at", &["/at"], json!({"epoch_unit": "ms", "zone": "UTC"}), json!([])),
        field(
            "space.position",
            &["/ll/0", "/ll/1"],
            json!({"datum": "WGS84", "axis_order": "lon_lat", "angle_unit": deg}),
            json!([{"op": "rename"}])
        ),
        field(
            "space.altitude",
            &["/h"],
            json!({"unit": "ft", "reference": unknown}),
            json!([{"op": "split", "separator": "=", "index": 1}, {"op": "cast", "to": "f64"}])
        ),
        field("space.speed", &["/k"], json!({"unit": "kn"}), json!([])),
        field("space.course", &["/c"], json!({"angle_unit": "rad", "reference": unknown}), json!([])),
    ]);
    mapping(&like(), fields, json!(["/n", "/e", "/k"]))
}

/// Each value worked out by hand from the message and the declared readings.
#[test]
fn every_target_comes_out_in_the_envelopes_units() {
    let env = decode(&everything(), &like()).expect("decodes");
    assert_eq!(env.identity.entity_id, "unseen:car-41");
    assert_eq!(env.identity.kind, "track");
    let Tri::Present(at) = env.time.observed_at else { panic!("no time") };
    assert_eq!((at.s, at.ns), (1_797_379_200, 250_000_000));
    let Tri::Present(space) = env.space else { panic!("no space") };
    let Tri::Present(p) = space.position else { panic!("no position") };
    assert_eq!((p.lat_deg, p.lon_deg), (47.3, 8.5));
    let Tri::Present(alt) = space.altitude else { panic!("no altitude") };
    assert!((alt.value_m - 30.48).abs() < 1e-9 && alt.reference == Tri::Unknown, "{alt:?}");
    let Tri::Present(speed) = space.speed_mps else { panic!("no speed") };
    assert!((speed - 5.144_444_444).abs() < 1e-8, "{speed}");
    let Tri::Present(course) = space.course else { panic!("no course") };
    assert!((course.value_deg - 171.887_338_539).abs() < 1e-8, "{course:?}");
    assert_eq!(env.payload.extensions.keys().collect::<Vec<_>>(), ["/e", "/k", "/n"]);
}

/// 3 m/s north and 4 west is 5 m/s towards 306.87 degrees (a 3-4-5 triangle); standing still is a
/// speed of 0 and no course.
#[test]
fn speeds_north_and_east_make_a_speed_and_a_course() {
    let two = |target: &str, declared: Value| {
        let steps = json!([{"op": "linear", "scale": 0.01, "offset": 0.0}, {"op": "north_east_to_speed_course"}]);
        field(target, &["/n", "/e"], declared, steps)
    };
    let like = json!({"n": 1, "e": 1});
    let course = json!({"angle_unit": "deg", "reference": "true"});
    let m = mapping(&like, json!([two("space.speed", json!({"unit": "m/s"})), two("space.course", course)]), json!([]));
    let space = |n: i32, e: i32| match decode(&m, &json!({"n": n, "e": e})).expect("decodes").space {
        Tri::Present(s) => (s.speed_mps, if let Tri::Present(c) = s.course { Some(c.value_deg) } else { None }),
        other => panic!("{other:?}"),
    };
    let (Tri::Present(speed), Some(course)) = space(300, -400) else { panic!("no speed or course") };
    assert!((speed - 5.0).abs() < 1e-12 && (course - 306.869_897_645_844).abs() < 1e-9, "{speed} {course}");
    assert_eq!(space(0, 0), (Tri::Present(0.0), None));
    assert_eq!(space(0, 100).1, Some(90.0));
    assert_eq!(space(-100, 0).1, Some(180.0));
}

/// The hash the spec gives for a message, made with `printf ... | sha256sum`.
#[test]
fn the_shape_is_the_hash_the_spec_says() {
    let message = json!({"b": {"x/y": null, "l": []}, "a": [1, true], "c": "s"});
    assert_eq!(shape(&leaves(&message)), "sha256:9886572cf8036538b90106b549ac23e84d943e4d4e189f52401446630c80d93d");
}

#[test]
fn what_a_mapping_was_not_made_for_is_quarantined() {
    let m = everything();
    let change = |at: &str, v: Value| {
        let mut message = like();
        *message.pointer_mut(at).expect("there") = v;
        message
    };
    let mut more = like();
    more["extra"] = json!(1);
    for (name, message, path) in [
        ("another shape", more, ""),
        ("a number that became a word", change("/k", json!("fast")), ""),
        ("another kind", change("/kind", json!("tram")), "/kind"),
        ("a word that is a level", change("/h", json!("OPEN")), "/h"),
        ("words with no number", change("/h", json!("h=high")), "/h"),
        ("a course past a turn", change("/c", json!(7.0)), "/c"),
        ("a time before 1970", change("/at", json!(-5)), "/at"),
    ] {
        let reasons = decode(&m, &message).expect_err(name);
        assert_eq!(reasons[0].path, path, "{name}: {reasons:?}");
    }
    // A level or a control, however it is written and whatever is around it.
    let noted = |note: &str| json!({"n": 1, "note": note});
    let m = mapping(&noted(""), json!([]), json!(["/n", "/note"]));
    for note in ["sealed//no-press", "Sealed", "x no-press y", "GUARDED_x", "No Press", "no_press;"] {
        let reasons = decode(&m, &noted(note)).expect_err(note);
        assert!(reasons[0].detail.contains("looks like a marking"), "{note}: {reasons:?}");
    }
    decode(&m, &noted("reopened unsealed press")).expect("no term in it");
    let keyed = json!({"n": 1, "Releasability": 2});
    let reasons = decode(&mapping(&keyed, json!([]), json!(["/n"])), &keyed).expect_err("a marking");
    assert_eq!(reasons[0].path, "/Releasability");
}

#[test]
fn two_zeros_are_no_position_and_a_proposed_field_is_not_run() {
    let mut message = like();
    message["ll"] = json!([0.0, 0]);
    let mut m = everything();
    m["fields"][4]["status"] = json!("proposed");
    let env = decode(&m, &message).expect("decodes");
    let Tri::Present(space) = env.space else { panic!("no space") };
    assert_eq!(space.position, Tri::Unknown);
    assert!(space.altitude.is_absent());
}

#[test]
fn a_mapping_that_says_too_little_or_too_much_does_not_load() {
    for (name, at, v, path) in [
        ("a feed named for an adapter", "/source/system", json!("mavlink"), "/source/system"),
        ("another format", "/source/format", json!("CSV"), "/source/format"),
        ("a zone", "/fields/2/declared/zone", json!("+02:00"), "/fields/2/declared/zone"),
        ("no such marking", "/default_marking/level", json!("NOPE"), "/default_marking/level"),
    ] {
        let mut m = everything();
        *m.pointer_mut(at).expect("there") = v;
        let reasons = load(&m).err().unwrap_or_else(|| panic!("{name}: loaded"));
        assert!(reasons.iter().any(|r| r.path == path), "{name}: {reasons:?}");
    }
    let mut m = everything();
    m["source"].as_object_mut().expect("an object").remove("tracks");
    assert_eq!(load(&m).err().expect("refused")[0].path, "/source/tracks");
    let time = json!({"epoch_unit": "s", "zone": "UTC"});
    let m = mapping(&like(), json!([field("time.valid_until", &["/at"], time, json!([]))]), json!([]));
    assert_eq!(load(&m).err().expect("refused")[0].path, "/fields/0/target");
}

/// The track's type comes from what the operator said the feed tracks, and the record passes
/// every check between the message and TAK.
#[test]
fn a_mapped_feed_reaches_tak_as_what_the_operator_said_it_tracks() {
    let reg = registry();
    let mapped = load(&everything()).expect("loads");
    let src = like().to_string();
    let report = run(&mapped, src.as_bytes(), &context(), &reg);
    assert!(matches!(report.outcomes[..], [Outcome::Accepted { .. }]), "{report:?}");
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let target = Target {
        stale_after_s: 60,
        msl_geoid: None,
        track_dimension: mapped.dimension(),
        detection_dimension: None,
        detection_range_m: None,
        detection_fov_deg: None,
    };
    let sent = tak::unit(&mapped, src.as_bytes(), &context(), &reg, &egress, target);
    let [Sent::Sent { event, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert!(event.contains(" type='a-u-G' how='h-g-i-g-o' "), "{event}");
    assert!(event.contains("lat='47.3' lon='8.5' hae='9999999'"), "{event}");
}
