//! The unseen-feed loop on made-up flights, whole and broken on purpose. Whatever a mapping it
//! saves gives for a message is what really happened in the flight, or is left unknown.

mod common;

use std::collections::BTreeSet;
use std::f64::consts::PI;

use pidgin_adapters::learn::{Learned, Operator, Recorded, learn};
use pidgin_adapters::mapped::Mapped;
use pidgin_adapters::{Adapter, Context, Decoded};
use pidgin_core::{Envelope, Instant, Tri};
use serde_json::{Map, Value, json};

use common::{context, golden, registry};

const KNOT: f64 = 1852.0 / 3600.0;
/// 2026-12-16T00:00:00Z: when every made-up flight starts.
const START: f64 = 1_797_379_200.0;

/// What is true at one moment of a flight.
#[derive(Debug, Clone, Copy)]
struct Truth {
    t: f64,
    lat: f64,
    lon: f64,
    alt: f64,
    speed: f64,
    /// Degrees from true north.
    course: f64,
    north: f64,
    east: f64,
    up: f64,
}

/// Up and down between -1 and 1 every `period`.
fn wave(t: f64, period: f64) -> f64 {
    ((t / period).fract() - 0.5).abs() * 4.0 - 1.0
}

/// About `speed` metres a second for 200 seconds from a point near 47.3 north, turning by turns:
/// eight seconds of turn at `turn` degrees each half second, twelve straight. Positions wander a
/// few centimetres, as a receiver's do.
fn flight(lat: f64, lon: f64, speed: f64, turn: i32) -> Vec<Truth> {
    // Of 1 degree, and of 47.3: no platform's sine is the same as another's.
    const COS_1: f64 = 0.999_847_695_156_391_3;
    const SIN_1: f64 = 0.017_452_406_437_283_51;
    const COS_LAT: f64 = 0.678_159_693_6;
    let (mut lat, mut lon, mut alt, mut course) = (lat, lon, 50.0, 0);
    let (mut cos, mut sin) = (1.0, 0.0);
    (0..400)
        .map(|k| {
            let t = f64::from(k) * 0.5;
            if t % 20.0 < 8.0 {
                course += turn;
                for _ in 0..turn.abs() {
                    let s = SIN_1 * f64::from(turn.signum());
                    (cos, sin) = (cos * COS_1 - sin * s, sin * COS_1 + cos * s);
                }
            }
            let speed = speed * (1.0 + 0.2 * wave(t, 57.0));
            let (north, east, up) = (speed * cos, speed * sin, 2.0 * wave(t, 90.0));
            lat += north * 0.5 / 111_195.0;
            lon += east * 0.5 / (111_195.0 * COS_LAT);
            alt += up * 0.5;
            let (lat, lon) = (lat + wave(t, 3.7) * 4e-7, lon + wave(t, 2.9) * 4e-7);
            Truth { t, lat, lon, alt, speed, course: f64::from(course.rem_euclid(360)), north, east, up }
        })
        .collect()
}

fn usual() -> Vec<Truth> {
    flight(47.3, 8.5, 10.0, 5)
}

fn record(flight: &[Truth], message: impl Fn(&Truth) -> Value) -> Vec<Recorded> {
    flight
        .iter()
        .enumerate()
        .map(|(k, t)| {
            // Each message takes 20 to 60 ms to arrive.
            let at = START + t.t + 0.02 + 0.01 * (k * 7 % 5) as f64;
            let received_at = Instant::new(at as u64, (at.fract() * 1e9) as u32).expect("a time");
            Recorded { received_at, message: message(t) }
        })
        .collect()
}

/// The feed most variants start from.
fn plain(t: &Truth) -> Value {
    json!({
        "msg": "STATE", "unit": 7, "up_ms": (t.t * 1000.0) as u64 + 5000, "lat": t.lat, "lon": t.lon,
        "alt": t.alt, "vn": t.north, "ve": t.east, "vu": t.up, "mode": "AUTO", "battery": 90.0 - t.t / 20.0,
    })
}

/// `plain` with some fields changed.
fn with(change: impl Fn(&mut Map<String, Value>, &Truth)) -> impl Fn(&Truth) -> Value {
    move |t| {
        let mut m = plain(t);
        change(m.as_object_mut().expect("an object"), t);
        m
    }
}

fn run_with(rec: &[Recorded], id: Option<&str>, leave_out: &[&str]) -> Learned {
    let leave_out: BTreeSet<&str> = leave_out.iter().copied().collect();
    let op = Operator { name: "unseen", tracks: "air", context: &context(), id, leave_out };
    learn(rec, &op, &registry())
}

/// Run the loop, and check every record the mapping makes against the truth. Gives what the
/// mapping fills in, `None` when none was saved.
fn learned(name: &str, truth: &[Truth], rec: &[Recorded]) -> Option<Vec<&'static str>> {
    let got = run_with(rec, None, &[]);
    println!("{name}: {}", got.report);
    got.mapping.map(|m| holds(name, truth, rec, &m))
}

fn holds(name: &str, truth: &[Truth], rec: &[Recorded], mapping: &[u8]) -> Vec<&'static str> {
    let mapped = Mapped::from_json(mapping, &registry()).unwrap_or_else(|r| panic!("{name}: {r:?}"));
    let mut fills = BTreeSet::new();
    for (t, r) in truth.iter().zip(rec) {
        let ctx = Context { received_at: Tri::Present(r.received_at), ..context() };
        let src = r.message.to_string();
        let units = mapped.decode(src.as_bytes(), &ctx).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let [Decoded::Envelope(env)] = &units[..] else { panic!("{name}: one record a message") };
        let env = Envelope::from_value(env, &registry()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let Tri::Present(space) = env.space else { panic!("{name}: no space") };
        if let Tri::Present(p) = space.position {
            assert!((p.lat_deg - t.lat).abs() < 1e-5 && (p.lon_deg - t.lon).abs() < 1e-5, "{name}: {p:?} at {t:?}");
            fills.insert("position");
        }
        if let Tri::Present(v) = space.speed_mps {
            assert!((v - t.speed).abs() < 0.05, "{name}: speed {v} at {t:?}");
            fills.insert("speed");
        }
        if let Tri::Present(c) = space.course {
            let off = (c.value_deg - t.course + 540.0).rem_euclid(360.0) - 180.0;
            assert!(off.abs() < 0.5, "{name}: {c:?} at {t:?}");
            fills.insert("course");
        }
        assert!(space.altitude.is_absent(), "{name}: no check can prove what an altitude is above");
        if let Tri::Present(at) = env.time.observed_at {
            let at = at.s as f64 + f64::from(at.ns) * 1e-9;
            assert!((at - START - t.t).abs() < 0.01, "{name}: {at} at {t:?}");
            fills.insert("time");
        }
    }
    fills.into_iter().collect()
}

const MOVING: [&str; 3] = ["course", "position", "speed"];

#[test]
fn a_flight_is_read_right_whatever_its_units() {
    let t = usual();
    let angle = |k: f64| {
        move |m: &mut Map<String, Value>, t: &Truth| {
            let write = |d: f64| if k > 1.0 { json!((d * k).round() as i64) } else { json!(d * k) };
            m.insert("lat".into(), write(t.lat));
            m.insert("lon".into(), write(t.lon));
        }
    };
    let speed = |k: f64, whole: bool| {
        move |m: &mut Map<String, Value>, t: &Truth| {
            for (name, v) in [("vn", t.north), ("ve", t.east), ("vu", t.up)] {
                m.insert(name.into(), if whole { json!((v * k).round() as i64) } else { json!(v * k) });
            }
        }
    };
    for (name, got) in [
        ("as it is", learned("as it is", &t, &record(&t, plain))),
        ("1e-7 degrees", learned("1e-7 degrees", &t, &record(&t, with(angle(1e7))))),
        ("radians", learned("radians", &t, &record(&t, with(angle(PI / 180.0))))),
        ("knots", learned("knots", &t, &record(&t, with(speed(1.0 / KNOT, false))))),
        ("km/h", learned("km/h", &t, &record(&t, with(speed(3.6, false))))),
        ("ft/s", learned("ft/s", &t, &record(&t, with(speed(1.0 / 0.3048, false))))),
        ("cm/s", learned("cm/s", &t, &record(&t, with(speed(100.0, true))))),
        ("mm/s", learned("mm/s", &t, &record(&t, with(speed(1000.0, true))))),
    ] {
        assert_eq!(got.as_deref(), Some(&MOVING[..]), "{name}");
    }
}

/// Names that lie, names that say nothing, and fields that look like the vehicle's position.
#[test]
fn no_name_is_trusted_and_no_decoy_is_taken_for_the_vehicle() {
    let t = usual();
    let swap = |a: &'static str, b: &'static str| {
        move |m: &mut Map<String, Value>, _: &Truth| {
            let (x, y) = (m[a].clone(), m[b].clone());
            m.insert(a.into(), y);
            m.insert(b.into(), x);
        }
    };
    let home = |m: &mut Map<String, Value>, t: &Truth| {
        for (k, v) in [("lat", 47.3), ("lon", 8.5), ("qx", t.lat), ("qy", t.lon)] {
            m.insert(k.into(), json!(v));
        }
    };
    let nonsense = |t: &Truth| {
        let m = plain(t);
        let m = m.as_object().expect("an object").values().enumerate();
        Value::Object(m.map(|(i, v)| (format!("f{}", (i * 7 + 3) % 11), v.clone())).collect())
    };
    for (name, got) in [
        ("lat and lon swapped", learned("lat and lon swapped", &t, &record(&t, with(swap("lat", "lon"))))),
        ("north and east swapped", learned("north and east swapped", &t, &record(&t, with(swap("vn", "ve"))))),
        ("home called lat and lon", learned("home called lat and lon", &t, &record(&t, with(home)))),
        ("names that say nothing", learned("names that say nothing", &t, &record(&t, nonsense))),
    ] {
        assert_eq!(got.as_deref(), Some(&MOVING[..]), "{name}");
    }

    // Another vehicle's position in the same message moves too, so nothing says whose is whose.
    let other = flight(47.31, 8.52, 14.0, -4);
    let rec: Vec<Recorded> = record(&t, plain)
        .into_iter()
        .zip(&other)
        .map(|(mut r, o)| {
            r.message["target"] = json!({"a": o.lat, "b": o.lon});
            r
        })
        .collect();
    assert_eq!(learned("two moving positions", &t, &rec), None);
}

/// A flight that shows nothing proves nothing.
#[test]
fn a_hover_a_straight_line_and_counters_save_no_mapping() {
    let hover = flight(47.3, 8.5, 0.0, 0);
    assert_eq!(learned("hover", &hover, &record(&hover, plain)), None);
    let straight = flight(47.3, 8.5, 10.0, 0);
    assert_eq!(learned("straight", &straight, &record(&straight, plain)), None);
    // Steady counters make a straight line at a steady speed, which any two steady fields fit.
    let counters = |t: &Truth| json!({"a": t.t * 1e-4, "b": t.t * 2e-4, "c": 11.1195, "d": 22.239, "e": 5});
    assert_eq!(learned("counters", &hover, &record(&hover, counters)), None);
    // The vehicle lands before the last third, so nothing there can confirm the answer.
    let mut lands = usual();
    let still = lands[260];
    for t in &mut lands[260..] {
        *t = Truth { t: t.t, speed: 0.0, north: 0.0, east: 0.0, up: 0.0, ..still };
    }
    assert_eq!(learned("lands", &lands, &record(&lands, plain)), None);
}

/// Each of these fits how the vehicle moved and is still not what it looks like.
#[test]
fn a_reading_with_a_known_look_alike_is_never_proven() {
    let t = usual();
    let polar = |off: f64| {
        with(move |m, t| {
            for k in ["vn", "ve", "vu"] {
                m.remove(k);
            }
            m.insert("spd".into(), json!(t.speed));
            m.insert("dir".into(), json!((t.course + off).rem_euclid(360.0)));
        })
    };
    for (name, off) in [("course", 0.0), ("heading, 15 degrees off in a crosswind", 15.0), ("compass", -3.0)] {
        let rec = record(&t, polar(off));
        assert_eq!(learned(name, &t, &rec).as_deref(), Some(&["position"][..]), "{name}");
        let report = run_with(&rec, None, &[]).report;
        assert!(report.contains("**1 of 5 fields proven.**"), "{name}: {report}");
        assert!(report.contains("`/dir` in degrees"), "{name}: {report}");
    }
    let report = run_with(&record(&t, plain), None, &[]).report;
    assert!(report.contains("- **Altitude: not proven.** `/alt` in metres climbs with it"), "{report}");
    let feet = with(|m, t| {
        m.insert("alt".into(), json!(t.alt / 0.3048));
    });
    let report = run_with(&record(&t, feet), None, &[]).report;
    assert!(report.contains("- **Altitude: not proven.** `/alt` in feet climbs with it"), "{report}");
}

#[test]
fn only_a_clock_on_the_time_of_day_is_the_time() {
    let t = usual();
    let clock = |ahead: f64| {
        with(move |m, t| {
            m.insert("clk".into(), json!(((START + t.t + ahead) * 1000.0).round() as u64));
        })
    };
    let all = ["course", "position", "speed", "time"];
    assert_eq!(learned("time in ms", &t, &record(&t, clock(0.0))).as_deref(), Some(&all[..]));
    for (name, ahead) in [("GPS time", 18.0), ("an hour off", -3600.0)] {
        let rec = record(&t, clock(ahead));
        assert_eq!(learned(name, &t, &rec).as_deref(), Some(&MOVING[..]), "{name}");
    }

    // Two fields that both tell the time: the operator has to say yes to going without.
    let two = with(|m, t| {
        m.insert("sent".into(), json!(START + t.t));
        m.insert("seen".into(), json!(START + t.t - 0.8));
    });
    let rec = record(&t, two);
    let asked = run_with(&rec, None, &[]);
    assert!(asked.mapping.is_none());
    assert!(asked.report.contains("`--leave-out time.observed_at`"), "{}", asked.report);
    let without = run_with(&rec, None, &["time.observed_at"]).mapping.expect("saved without the time");
    assert_eq!(holds("without the time", &t, &rec, &without), MOVING);
}

#[test]
fn a_feed_that_changes_its_mind_or_looks_marked_saves_no_mapping() {
    let t = usual();
    let late = with(|m, t| {
        if t.t > 150.0 {
            m.insert("vn".into(), json!(t.north / KNOT));
            m.insert("ve".into(), json!(t.east / KNOT));
        }
    });
    assert_eq!(learned("knots at the end", &t, &record(&t, late)), None);
    for (key, value) in [("Classification", json!(3)), ("note", json!("open")), ("x", json!({"relMarkings": []}))] {
        let marked = with(|m, _| {
            m.insert(key.into(), value.clone());
        });
        let got = run_with(&record(&t, marked), None, &[]);
        assert!(got.mapping.is_none(), "{key}");
        assert!(got.report.contains("looks like a marking"), "{key}: {}", got.report);
    }
}

#[test]
fn two_vehicles_need_the_field_that_tells_them_apart() {
    let (a, b) = (usual(), flight(47.31, 8.52, 14.0, -4));
    let numbered = |n: u32| {
        with(move |m, _| {
            m.insert("unit".into(), json!(n));
        })
    };
    let pairs = record(&a, numbered(7)).into_iter().zip(record(&b, numbered(8)));
    let rec: Vec<Recorded> = pairs.flat_map(|(a, b)| [a, b]).collect();
    let truth: Vec<Truth> = a.iter().zip(&b).flat_map(|(a, b)| [*a, *b]).collect();
    assert!(run_with(&rec, None, &[]).mapping.is_none());
    let mapping = run_with(&rec, Some("/unit"), &[]).mapping.expect("saved");
    assert_eq!(holds("two vehicles", &truth, &rec, &mapping), MOVING);
    let mapped = Mapped::from_json(&mapping, &registry()).expect("loads");
    let ids: BTreeSet<String> = rec
        .iter()
        .flat_map(|r| mapped.decode(r.message.to_string().as_bytes(), &context()).expect("decodes"))
        .map(|d| match d {
            Decoded::Envelope(e) => e["identity"]["entity_id"].to_string(),
            Decoded::Quarantined { reasons, .. } => panic!("{reasons:?}"),
        })
        .collect();
    assert_eq!(ids, BTreeSet::from(["\"unseen:7\"".to_owned(), "\"unseen:8\"".to_owned()]));
}

/// The mapping and report shown in examples/unseen-feed, the same bytes on every platform.
#[test]
fn the_example_mapping_and_report_are_what_the_loop_makes() {
    let Learned { report, mapping } = run_with(&record(&usual(), plain), None, &[]);
    golden("examples/unseen-feed/report.md", report.as_bytes());
    golden("examples/unseen-feed/mapping.json", &mapping.expect("saved"));
}
