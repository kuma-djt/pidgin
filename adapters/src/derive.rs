//! Declared transforms that compute a primitive from others the record already carries. Each is
//! named in the declaration (`spec/v0/declaration.md`, the closed transform set) and in the
//! record's provenance chain, so a derived value is never mistaken for a measured one.

use pidgin_core::Tri;
use pidgin_core::envelope::{Bearing, Detection, Hop, Position, Range, Sensor};

use crate::Adapter;
use crate::build::mapping_hash;
use crate::velocity::{atan, sin_cos};

/// The provenance step that marks a position computed by [`range_bearing_to_position`].
pub const RANGE_BEARING_STEP: &str = "derive:space.position:range_bearing_to_position";

/// WGS 84: semi-major axis in metres and flattening.
const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;

/// The target position a detection implies, when it carries a located sensor, a bearing from
/// true north and a range; `None` otherwise (a magnetic, grid or sensor-relative bearing, an
/// unknown value, no sensor position). The ground distance is `range * cos(elevation)` with an
/// elevation, the range itself without one. Also returns the provenance hop that names it.
pub fn range_bearing_to_position(a: &dyn Adapter, d: &Detection) -> Option<(Position, Hop)> {
    let (Tri::Present(Sensor { position: Tri::Present(site), .. }), Tri::Present(b), Tri::Present(r)) =
        (&d.sensor, &d.bearing, &d.range)
    else {
        return None;
    };
    let Bearing { azimuth_deg, reference: Tri::Present(reference), elevation_deg, .. } = b else { return None };
    if reference != "true" {
        return None;
    }
    let Range { value_m, .. } = r;
    let ground = match elevation_deg {
        Tri::Present(e) => value_m * sin_cos(*e).1,
        Tri::Absent => *value_m,
        Tri::Unknown => return None,
    };
    let (lat_deg, lon_deg) = direct(site.lat_deg, site.lon_deg, *azimuth_deg, ground)?;
    let hop = Hop { step: RANGE_BEARING_STEP.to_owned(), mapping_hash: mapping_hash(a) };
    Some((Position { lat_deg, lon_deg }, hop))
}

/// The direct geodesic problem on WGS 84 (Vincenty 1975): the point `s` metres from
/// `lat1, lon1` along the initial azimuth `az1` (degrees from true north). Converges for every
/// distance a sensor measures, within 200 steps; `None` when it does not (a range of many
/// times round the Earth), so no position is derived. Checked against GeographicLib in the tests.
fn direct(lat1: f64, lon1: f64, az1: f64, s: f64) -> Option<(f64, f64)> {
    let b = A * (1.0 - F);
    let (sin_a1, cos_a1) = sin_cos(az1);
    let (sin_lat1, cos_lat1) = sin_cos(lat1);
    let reduced = (1.0 - F) * sin_lat1;
    let norm = (reduced * reduced + cos_lat1 * cos_lat1).sqrt();
    let (sin_u1, cos_u1) = (reduced / norm, cos_lat1 / norm);
    let sigma1 = atan2(sin_u1, cos_u1 * cos_a1);
    let sin_alpha = cos_u1 * sin_a1;
    let cos2_alpha = 1.0 - sin_alpha * sin_alpha;
    let u2 = cos2_alpha * (A * A - b * b) / (b * b);
    let k1 = ((1.0 + u2).sqrt() - 1.0) / ((1.0 + u2).sqrt() + 1.0);
    let big_a = (1.0 + k1 * k1 / 4.0) / (1.0 - k1);
    let big_b = k1 * (1.0 - 3.0 * k1 * k1 / 8.0);
    let mut sigma = s / (b * big_a);
    let (mut sin_s, mut cos_s, mut cos_2sm);
    let mut converged = false;
    for _ in 0..200 {
        cos_2sm = sin_cos_rad(2.0 * sigma1 + sigma).1;
        (sin_s, cos_s) = sin_cos_rad(sigma);
        let delta = big_b
            * sin_s
            * (cos_2sm
                + big_b / 4.0
                    * (cos_s * (-1.0 + 2.0 * cos_2sm * cos_2sm)
                        - big_b / 6.0 * cos_2sm * (-3.0 + 4.0 * sin_s * sin_s) * (-3.0 + 4.0 * cos_2sm * cos_2sm)));
        let next = s / (b * big_a) + delta;
        let done = (next - sigma).abs() < 1e-12;
        sigma = next;
        if done {
            converged = true;
            break;
        }
    }
    if !converged {
        return None;
    }
    cos_2sm = sin_cos_rad(2.0 * sigma1 + sigma).1;
    (sin_s, cos_s) = sin_cos_rad(sigma);
    let x = sin_u1 * sin_s - cos_u1 * cos_s * cos_a1;
    let lat2 = atan2(sin_u1 * cos_s + cos_u1 * sin_s * cos_a1, (1.0 - F) * (sin_alpha * sin_alpha + x * x).sqrt());
    let lambda = atan2(sin_s * sin_a1, cos_u1 * cos_s - sin_u1 * sin_s * cos_a1);
    let c = F / 16.0 * cos2_alpha * (4.0 + F * (4.0 - 3.0 * cos2_alpha));
    let l = lambda
        - (1.0 - c) * F * sin_alpha * (sigma + c * sin_s * (cos_2sm + c * cos_s * (-1.0 + 2.0 * cos_2sm * cos_2sm)));
    let lon2 =
        (lon1.to_radians() + l + std::f64::consts::PI).rem_euclid(2.0 * std::f64::consts::PI) - std::f64::consts::PI;
    Some((lat2.to_degrees(), lon2.to_degrees()))
}

/// Sine and cosine of `rad` radians, by way of [`sin_cos`] so every platform gives the same
/// bits; a libm `sin`, `cos` or `atan2` may differ in the last place between platforms, and a
/// last-place difference here changes the record ID.
fn sin_cos_rad(rad: f64) -> (f64, f64) {
    sin_cos(rad.to_degrees())
}

/// `y.atan2(x)` by way of [`atan`], for the reason given at [`sin_cos_rad`].
fn atan2(y: f64, x: f64) -> f64 {
    use std::f64::consts::{FRAC_PI_2, PI};
    match (x, y) {
        (x, y) if x > 0.0 => atan(y / x),
        (x, y) if x < 0.0 => atan(y / x) + if y >= 0.0 { PI } else { -PI },
        (_, y) if y > 0.0 => FRAC_PI_2,
        (_, y) if y < 0.0 => -FRAC_PI_2,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Geodesic.WGS84.Direct(lat1, lon1, az1, s12)` from GeographicLib 2.0 (Karney's
    /// algorithm, an independent implementation), run by hand on 2026-12-23. Within 1e-9
    /// degrees, about 0.1 mm.
    const GEOGRAPHICLIB: &[(f64, f64, f64, f64, f64, f64)] = &[
        (21.3, -157.9, 45.0, 1500.0, 21.309579263950628, -157.88977721338813),
        (51.0, -1.5, 270.0, 150000.0, 50.98046533251029, -3.636224859001833),
        (-33.9, 151.2, 135.5, 250000.0, -35.49230871129095, 153.13100507195932),
        (0.0, 0.0, 0.0, 10000.0, 0.09043694695086246, 0.0),
        (89.0, 10.0, 180.0, 5000.0, 88.95523468574721, 10.0),
        (10.0, 179.99, 90.0, 20000.0, 9.999950016682531, -179.82758378359512),
        (40.0, -75.0, 359.9, 0.0, 40.0, -75.0),
    ];

    #[test]
    fn direct_matches_geographiclib() {
        for &(lat1, lon1, az1, s, lat2, lon2) in GEOGRAPHICLIB {
            let (lat, lon) = direct(lat1, lon1, az1, s).expect("converges");
            assert!((lat - lat2).abs() < 1e-9 && (lon - lon2).abs() < 1e-9, "{lat1},{lon1} {az1} {s}: {lat},{lon}");
        }
    }

    #[test]
    fn a_range_that_never_converges_derives_nothing() {
        // From Codex's review of PR 29: this never met the convergence test.
        assert_eq!(direct(6.0, 0.0, 132.0, 83_176_377_110_267.1), None);
    }
}
