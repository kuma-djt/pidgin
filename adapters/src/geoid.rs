//! Geoid height: how far the geoid (mean sea level) is above the WGS 84 ellipsoid. A source
//! that gives altitude above mean sea level needs it for a target that wants height above the
//! ellipsoid (CoT's `hae`): hae = msl + N.
//!
//! N comes from EGM96 on GeographicLib's 15-minute grid ([`../geoid/README.md`]), read the way
//! GeographicLib's `Geoid` class reads it with bilinear interpolation, so `GeoidEval -l` on the
//! same file gives the same heights. The grid is within 1.152 m of EGM96 itself everywhere.
//! Basic IEEE arithmetic only, so every platform gives the same bits.

/// A geoid model an operator can declare for a feed's MSL altitudes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Geoid {
    Egm96,
}

impl Geoid {
    /// The name `<__pidgin>` and the command line use.
    pub fn name(self) -> &'static str {
        match self {
            Geoid::Egm96 => "EGM96",
        }
    }

    pub fn from_name(name: &str) -> Option<Geoid> {
        name.eq_ignore_ascii_case("egm96").then_some(Geoid::Egm96)
    }

    /// Geoid height N in metres at a WGS 84 latitude and longitude in degrees.
    pub fn height(self, lat_deg: f64, lon_deg: f64) -> f64 {
        match self {
            Geoid::Egm96 => egm96(lat_deg, lon_deg),
        }
    }
}

const PGM: &[u8] = include_bytes!("../geoid/egm96-15.pgm");
/// The header ends with "1440 721\n65535\n" at this byte; big-endian u16 samples follow, row by
/// row from 90N, each row from 0E eastward. Checked by `the_grid_header_is_what_the_reader_assumes`.
const HEADER: usize = 408;
const WIDTH: usize = 1440;
const HEIGHT: usize = 721;
/// Samples per degree.
const RES: f64 = 4.0;
/// N = OFFSET + SCALE * sample, from the header.
const OFFSET: f64 = -108.0;
const SCALE: f64 = 0.003;

fn sample(x: usize, y: usize) -> f64 {
    let at = HEADER + 2 * (y * WIDTH + x % WIDTH);
    f64::from(u16::from_be_bytes([PGM[at], PGM[at + 1]]))
}

fn egm96(lat: f64, lon: f64) -> f64 {
    let fx = lon.rem_euclid(360.0) * RES;
    let fy = (90.0 - lat.clamp(-90.0, 90.0)) * RES;
    // The last row is 90S: a point there interpolates in the row above it.
    let (x, y) = (fx.floor(), fy.floor().min((HEIGHT - 2) as f64));
    let (fx, fy) = (fx - x, fy - y);
    let (x, y) = (x as usize, y as usize);
    let a = (1.0 - fx) * sample(x, y) + fx * sample(x + 1, y);
    let b = (1.0 - fx) * sample(x, y + 1) + fx * sample(x + 1, y + 1);
    OFFSET + SCALE * ((1.0 - fy) * a + fy * b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_header_is_what_the_reader_assumes() {
        let header = std::str::from_utf8(&PGM[..HEADER]).expect("text header");
        for line in ["P5\n", "# Offset -108\n", "# Scale 0.003\n", "# Origin 90N 0E\n", "\n1440 721\n65535\n"] {
            assert!(header.contains(line), "{line:?} not in the header");
        }
        assert!(header.ends_with("65535\n"));
        assert_eq!(PGM.len(), HEADER + 2 * WIDTH * HEIGHT);
    }

    /// GeographicLib's GeoidEval manual: Timbuktu, 16:46:33N 3:00:34W, has an EGM96 geoid
    /// height of 28.7068 m (from its 5-minute grid). This grid read bilinearly is within 1.152 m
    /// of EGM96 anywhere.
    #[test]
    fn timbuktu_matches_the_geoideval_manual() {
        let lat = 16.0 + 46.0 / 60.0 + 33.0 / 3600.0;
        let lon = -(3.0 + 34.0 / 3600.0);
        let n = Geoid::Egm96.height(lat, lon);
        assert!((n - 28.7068).abs() < 1.152, "{n}");
    }

    #[test]
    fn grid_points_are_exact_and_longitude_wraps() {
        // At a grid point bilinear interpolation is the sample itself.
        assert_eq!(egm96(90.0, 0.0), OFFSET + SCALE * sample(0, 0));
        assert_eq!(egm96(-90.0, 0.0), OFFSET + SCALE * sample(0, HEIGHT - 1));
        assert_eq!(egm96(10.0, -0.25), egm96(10.0, 359.75));
        assert_eq!(egm96(10.0, 360.0), egm96(10.0, 0.0));
        assert!((egm96(10.0, 359.9) - egm96(10.0, -0.1)).abs() < 1e-9);
    }
}
