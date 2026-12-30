//! Encoders write a value off its field's grid to the nearest step, and the rounding is
//! reported: the error is at most half a step, and no other field moves. A value the format
//! cannot hold at all (out of range, onto a sentinel) is still an encode error.
#![allow(clippy::disallowed_methods)] // gate: allow the platform's libm is the outside check here, to a tolerance

mod common;

use std::sync::LazyLock;

use pidgin_adapters::{Context, Rounded, build, by_id, encode_reporting, run};
use pidgin_core::{Envelope, Outcome, Tri};
use proptest::prelude::*;

use common::{adapter_fixtures, context, read, registry};

const MPS_PER_KN: f64 = 1852.0 / 3600.0;
const LAT: &str = "/space/position/lat_deg";
const LON: &str = "/space/position/lon_deg";
const ALT: &str = "/space/altitude/value_m";
const SPEED: &str = "/space/speed_mps";
const COURSE: &str = "/space/course/value_deg";

static CTX: LazyLock<Context> = LazyLock::new(context);
/// Every adapter fixture unit whose records are all accepted, as (adapter, envelopes).
static UNITS: LazyLock<Vec<(&'static str, Vec<Envelope>)>> = LazyLock::new(|| {
    let reg = registry();
    adapter_fixtures()
        .into_iter()
        .filter_map(|(id, path, _)| {
            let a = by_id(&id).expect("adapter");
            let report = run(a, &read(&format!("fixtures/{path}")), &CTX, &reg);
            report.accepted().then(|| {
                let envs = report.outcomes.into_iter().map(|o| match o {
                    Outcome::Accepted { envelope, .. } => *envelope,
                    _ => unreachable!("accepted"),
                });
                (a.id(), envs.collect())
            })
        })
        .collect()
});

/// The value at `pointer`, if present, for mutation.
fn slot<'a>(env: &'a mut Envelope, pointer: &str) -> Option<&'a mut f64> {
    let Tri::Present(s) = &mut env.space else { return None };
    match pointer {
        LAT | LON => match &mut s.position {
            Tri::Present(p) => Some(if pointer == LAT { &mut p.lat_deg } else { &mut p.lon_deg }),
            _ => None,
        },
        ALT => match &mut s.altitude {
            Tri::Present(a) => Some(&mut a.value_m),
            _ => None,
        },
        SPEED => match &mut s.speed_mps {
            Tri::Present(v) => Some(v),
            _ => None,
        },
        _ => match &mut s.course {
            Tri::Present(c) => Some(&mut c.value_deg),
            _ => None,
        },
    }
}

/// Half the step `adapter` writes the primitive at in `env`; `None` when it is not a fixed step.
fn half_step(adapter: &str, env: &Envelope, pointer: &str) -> Option<f64> {
    let step = match (adapter, pointer) {
        ("adsb", _) => 0.0,
        ("ais", LAT | LON) => 1.0 / 600_000.0,
        ("ais", SPEED) => 0.1 * MPS_PER_KN,
        ("ais", COURSE) => 0.1,
        ("cat048", ALT) => 25.0 * 0.3048,
        ("cat048", SPEED) => 1852.0 / 16_384.0,
        ("cat048", COURSE) => 360.0 / 65_536.0,
        ("cat062", LAT | LON) => 180.0 / f64::from(1 << 25),
        ("cat062", ALT) => 6.25 * 0.3048,
        ("klv", LAT) => 180.0 / 4_294_967_294.0,
        ("klv", LON) => 360.0 / 4_294_967_294.0,
        ("klv", ALT) => 19_900.0 / 65_535.0,
        ("mavlink", LAT | LON) => 1e-7,
        ("mavlink", ALT) => 1e-3,
        ("meshcore", LAT | LON) => 1e-6,
        ("meshtastic", LAT | LON) => 1e-7,
        ("meshtastic", ALT) => 1.0,
        ("meshtastic", SPEED) => 1.0 / 3.6,
        ("meshtastic", COURSE) => 1e-5,
        ("remoteid", LAT | LON) => 1e-7,
        ("remoteid", ALT) => 0.5,
        ("remoteid", COURSE) => 1.0,
        // 0.25 m/s up to 63.75 m/s, 0.75 m/s above.
        ("remoteid", SPEED) => match env.space {
            Tri::Present(ref s) if matches!(s.speed_mps, Tri::Present(v) if v > 63.75) => 0.75,
            _ => 0.25,
        },
        ("cot", _) => {
            let attr = match pointer {
                LAT => "/event/point/@lat",
                LON => "/event/point/@lon",
                ALT => "/event/point/@hae",
                SPEED => "/event/detail/track/@speed",
                _ => "/event/detail/track/@course",
            };
            let digits = build::ext(env, &format!("{attr}/digits"))?.as_i64()?;
            10f64.powi(-(digits as i32))
        }
        _ => return None,
    };
    Some(step / 2.0)
}

fn within(a: f64, b: f64, bound: f64) -> bool {
    (a - b).abs() <= bound + 1e-9 * a.abs().max(1.0)
}

/// What a reader gets back for `pointer` in record `record`: the rounded value if reported.
/// An absent course goes with a speed of 0, whose components are 0 at any angle, so it reads as 0.
fn read_back(rounded: &[Rounded], env: &Envelope, record: usize, pointer: &str) -> f64 {
    rounded
        .iter()
        .find(|r| r.record == record && r.pointer == pointer)
        .map_or_else(|| slot(&mut env.clone(), pointer).map_or(0.0, |v| *v), |r| r.written.expect("written"))
}

proptest! {
    #[test]
    fn an_off_grid_value_rounds_to_within_half_a_step(
        unit in any::<prop::sample::Index>(),
        record in any::<prop::sample::Index>(),
        field in 0..5usize,
        delta in -3.0..3.0f64,
        scale in -7..=1i32,
    ) {
        let (adapter, envs) = &UNITS[unit.index(UNITS.len())];
        let mut envs = envs.clone();
        let k = record.index(envs.len());
        let pointer = [LAT, LON, ALT, SPEED, COURSE][field];
        let Some(v) = slot(&mut envs[k], pointer) else { return Ok(()) };
        *v += delta * 10f64.powi(scale);
        if pointer == COURSE {
            *v = v.rem_euclid(360.0);
        }
        let value = *v;
        let a = by_id(adapter).expect("adapter");
        // Refusing is allowed: out of range, a sentinel, or ADS-B's exact-only units.
        let Ok((_, rounded)) = encode_reporting(a, &envs, &CTX) else { return Ok(()) };
        let env = &envs[k];
        let velocity_step = match *adapter {
            "cat062" => Some(0.25),
            "mavlink" => Some(0.01),
            "klv" => Some(654.0 / 65_534.0),
            _ => None,
        };
        if let Some(step) = velocity_step.filter(|_| matches!(pointer, SPEED | COURSE)) {
            // CAT062's I062/185, MAVLink's vx and vy and KLV's north and east velocities hold two
            // components, each comes back within half a step.
            for r in &rounded {
                prop_assert!(r.record == k && matches!(r.pointer, SPEED | COURSE), "{r:?}");
            }
            let s = read_back(&[], env, k, SPEED);
            let c = read_back(&[], env, k, COURSE).to_radians();
            let s2 = read_back(&rounded, env, k, SPEED);
            let c2 = read_back(&rounded, env, k, COURSE).to_radians();
            prop_assert!(within(s * c.sin(), s2 * c2.sin(), step / 2.0), "east: {s} m/s at {c} vs {s2} at {c2}");
            prop_assert!(within(s * c.cos(), s2 * c2.cos(), step / 2.0), "north: {s} m/s at {c} vs {s2} at {c2}");
            return Ok(());
        }
        for r in &rounded {
            prop_assert!(r.record == k && r.pointer == pointer, "only the changed field moves: {r:?}");
            let written = r.written.expect("written back");
            let bound = half_step(adapter, env, pointer).expect("a fixed step");
            let off = (value - written).abs();
            let off = if pointer == COURSE { off.min(360.0 - off) } else { off };
            prop_assert!(within(off, 0.0, bound), "{adapter} {pointer}: {value} written as {written}");
        }
    }
}

/// A fixture unit of `adapter` and a record in it that carries `pointer`.
fn with(adapter: &str, pointer: &str) -> (Vec<Envelope>, usize) {
    UNITS
        .iter()
        .filter(|(a, _)| *a == adapter)
        .find_map(|(_, envs)| {
            let mut envs = envs.clone();
            let k = (0..envs.len()).find(|&k| slot(&mut envs[k], pointer).is_some())?;
            Some((envs, k))
        })
        .unwrap_or_else(|| panic!("no {adapter} fixture has {pointer}"))
}

/// The property above is not vacuous: each stepped adapter rounds and reports one value.
#[test]
fn each_stepped_adapter_reports_a_rounding() {
    for adapter in ["ais", "cat062", "cot", "klv", "mavlink", "meshcore", "meshtastic", "remoteid"] {
        let (mut envs, k) = with(adapter, LAT);
        let lat = slot(&mut envs[k], LAT).unwrap();
        *lat += 3e-11;
        let value = *lat;
        let (_, rounded) = encode_reporting(by_id(adapter).unwrap(), &envs, &CTX).expect("encodes");
        assert_eq!(rounded.len(), 1, "{adapter}: {rounded:?}");
        assert_eq!((rounded[0].record, rounded[0].pointer, rounded[0].value), (k, LAT, value));
    }
}

/// ADS-B JSON numbers hold any value: it writes the given value, with nothing to report.
#[test]
fn adsb_writes_the_value_given() {
    let (mut envs, k) = with("adsb", SPEED);
    *slot(&mut envs[k], SPEED).unwrap() += 1e-3;
    let (_, rounded) = encode_reporting(by_id("adsb").unwrap(), &envs, &CTX).expect("encodes");
    assert_eq!(rounded, []);
}

/// 359.96 degrees is 0.0 to the nearest tenth, not a value past AIS's 359.9.
#[test]
fn ais_course_wraps_at_north() {
    let (mut envs, k) = with("ais", COURSE);
    *slot(&mut envs[k], COURSE).unwrap() = 359.96;
    let (_, rounded) = encode_reporting(by_id("ais").unwrap(), &envs, &CTX).expect("encodes");
    assert_eq!(rounded.iter().map(|r| r.written).collect::<Vec<_>>(), [Some(0.0)]);
}
