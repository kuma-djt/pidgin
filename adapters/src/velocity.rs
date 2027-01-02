//! Ground velocity held as two integer components, east and north, each a whole number of
//! one step (CAT062's I062/185 in 0.25 m/s; MAVLink's GLOBAL_POSITION_INT in cm/s), and the
//! speed and true course the envelope carries. Speed and course come from the components; an
//! encoder keeps the source's own components when speed and course still agree with them, and
//! otherwise rebuilds each from speed and course to the nearest step.
//!
//! Trigonometry from IEEE basic operations and square root only, so every platform gives the
//! same bits.

/// Arctangent from IEEE basic operations and square root only, so every platform gives the
/// same bits (a libm `atan2` may differ in the last place between platforms).
pub(crate) fn atan(t: f64) -> f64 {
    let (neg, t) = if t < 0.0 { (true, -t) } else { (false, t) };
    let (inv, mut t) = if t > 1.0 { (true, 1.0 / t) } else { (false, t) };
    // atan(t) = 2 atan(t / (1 + sqrt(1 + t^2))), twice: |t| <= tan(pi/16) < 0.2.
    for _ in 0..2 {
        t /= 1.0 + (1.0 + t * t).sqrt();
    }
    let t2 = t * t;
    let (mut term, mut sum) = (t, 0.0);
    for n in 0..16 {
        let k = f64::from(2 * n + 1);
        sum += if n % 2 == 0 { term / k } else { -term / k };
        term *= t2;
    }
    let mut r = 4.0 * sum;
    if inv {
        r = std::f64::consts::FRAC_PI_2 - r;
    }
    if neg { -r } else { r }
}

/// Sine and cosine of `deg` degrees from IEEE basic operations only, for the reason given at
/// [`atan`].
pub(crate) fn sin_cos(deg: f64) -> (f64, f64) {
    let d = deg.rem_euclid(360.0);
    let quadrant = (d / 90.0).floor();
    let x = (d - 90.0 * quadrant) * (std::f64::consts::PI / 180.0);
    // Taylor series on [0, pi/2]; the 13th terms are far below the last place.
    let (mut sin, mut cos, mut ts, mut tc) = (0.0, 0.0, x, 1.0);
    for n in 0..13 {
        sin += ts;
        cos += tc;
        let k = f64::from(2 * n + 1);
        ts *= -x * x / ((k + 1.0) * (k + 2.0));
        tc *= -x * x / (k * (k + 1.0));
    }
    match quadrant as u8 {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

/// Speed (m/s) and, when moving, course (degrees from true north) for components `east` and
/// `north` of `step` m/s each.
pub fn speed_course(east: i64, north: i64, step: f64) -> (f64, Option<f64>) {
    (((east * east + north * north) as f64).sqrt() * step, course(east as f64, north as f64))
}

/// The bearing of (`east`, `north`) in degrees from true north; `None` for no motion.
pub fn course(east: f64, north: f64) -> Option<f64> {
    let deg = 180.0 / std::f64::consts::PI;
    let c = if north == 0.0 {
        match east {
            0.0 => return None,
            _ if east > 0.0 => 90.0,
            _ => 270.0,
        }
    } else {
        atan(east / north) * deg + if north > 0.0 { 0.0 } else { 180.0 }
    };
    let c = if c < 0.0 { c + 360.0 } else { c };
    Some(if c >= 360.0 { 0.0 } else { c })
}

/// The (east, north) components to write for `speed` and `course`: the source's own when they
/// agree with both, else each rebuilt to the nearest step. `None` when neither is present.
/// `Err` names why they cannot be written: a course with no speed, or a nonzero speed with no
/// course.
pub fn components(
    source: Option<(i64, i64)>,
    speed: Option<f64>,
    course: Option<f64>,
    step: f64,
) -> Result<Option<(i64, i64)>, &'static str> {
    let agrees = |(e, n): (i64, i64)| {
        let (s, c) = speed_course(e, n, step);
        let same = |a: Option<f64>, b: Option<f64>| a.zip(b).map_or(a == b, |(a, b)| close(a, b));
        same(Some(s), speed) && same(c, course)
    };
    match (speed, course) {
        (None, None) => Ok(None),
        _ if source.is_some_and(agrees) => Ok(source),
        (Some(s), Some(c)) => {
            let (sin, cos) = sin_cos(c);
            Ok(Some(((s * sin / step).round() as i64, (s * cos / step).round() as i64)))
        }
        (Some(0.0), None) => Ok(Some((0, 0))),
        _ => Err("components need both speed and a true course, or a speed of 0"),
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn course_at_the_cardinal_points_is_exact() {
        assert_eq!(speed_course(0, 4, 0.25), (1.0, Some(0.0)));
        assert_eq!(speed_course(4, 0, 0.25), (1.0, Some(90.0)));
        assert_eq!(speed_course(0, -4, 0.25), (1.0, Some(180.0)));
        assert_eq!(speed_course(-4, 0, 0.25), (1.0, Some(270.0)));
        assert_eq!(speed_course(0, 0, 0.25), (0.0, None));
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // gate: allow the platform's libm is the outside check here, to a tolerance
    fn atan_matches_the_platform_closely() {
        for t in [-1e6, -3.0, -1.0, -0.3, -1e-9, 0.0, 1e-9, 0.2, 0.5, 1.0, 2.0, 7.5, 1e6] {
            assert!((atan(t) - f64::atan(t)).abs() < 1e-14, "{t}");
        }
        let (_, c) = speed_course(3, 4, 0.25);
        assert!((c.unwrap() - 36.869_897_645_844_02).abs() < 1e-12);
    }
}
