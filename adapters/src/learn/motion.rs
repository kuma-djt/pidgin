//! What fits how the thing moved: every pair of fields that could be a position, in every scale,
//! against every field that could be its speed.
//!
//! A reading is scored on windows of the recording in which the position it gives moved a set
//! distance: how far the movement the speeds add up to is from the movement the positions show,
//! as a share of the distance. No field's name is ever read.

use std::collections::{BTreeMap, BTreeSet};

use crate::velocity::{course, sin_cos};

/// Metres in one degree of latitude on a sphere the size of the Earth. Within 0.6% of the WGS 84
/// ellipsoid everywhere, well inside the fits below.
const M_PER_DEG: f64 = 111_195.0;
/// The distances a window may cover, longest first. A longer one drowns position noise.
const DISTANCES_M: [f64; 4] = [200.0, 100.0, 50.0, 25.0];
/// Window starts looked at, spread over the recording.
const STARTS: usize = 200;
/// Fewest windows, and fewest that do not overlap, that say anything.
const WINDOWS: usize = 20;
const APART: usize = 3;
/// A reading fits when half its windows are this close and four in five within `MOST`. Any other
/// reading is ruled out only when its median is past `RIVAL` and past four times the best one's,
/// so a close call is never settled.
const MEDIAN: f64 = 0.05;
const MOST: f64 = 0.15;
const RIVAL: f64 = 0.06;
/// Another moving position this near, in degrees, could be the vehicle's own.
const NEAR_DEG: f64 = 5.0;

/// How a source may write a latitude or longitude: degrees in one count, and how a mapping says so.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unit {
    pub label: &'static str,
    /// The unit the declaration names, after `scale`.
    pub declared: &'static str,
    pub scale: f64,
}

impl Unit {
    const fn new(label: &'static str, declared: &'static str, scale: f64) -> Unit {
        Unit { label, declared, scale }
    }
    /// One count in metres, metres a second, degrees or seconds.
    pub fn size(self) -> f64 {
        self.scale * crate::mapped::unit(self.declared)
    }
}

const ANGLES: [Unit; 5] = [
    Unit::new("degrees", "deg", 1.0),
    Unit::new("1e-7 degrees", "deg", 1e-7),
    Unit::new("1e-6 degrees", "deg", 1e-6),
    Unit::new("1e-5 degrees", "deg", 1e-5),
    Unit::new("radians", "rad", 1.0),
];
const HEADINGS: [Unit; 4] = [
    Unit::new("degrees", "deg", 1.0),
    Unit::new("0.1 degrees", "deg", 0.1),
    Unit::new("0.01 degrees", "deg", 0.01),
    Unit::new("radians", "rad", 1.0),
];
pub const SPEEDS: [Unit; 9] = [
    Unit::new("m/s", "m/s", 1.0),
    Unit::new("knots", "kn", 1.0),
    Unit::new("km/h", "km/h", 1.0),
    Unit::new("mph", "mph", 1.0),
    Unit::new("ft/s", "m/s", 0.3048),
    Unit::new("0.1 m/s", "m/s", 0.1),
    Unit::new("0.1 knots", "kn", 0.1),
    Unit::new("cm/s", "m/s", 0.01),
    Unit::new("mm/s", "m/s", 0.001),
];
const HEIGHTS: [Unit; 4] = [
    Unit::new("metres", "m", 1.0),
    Unit::new("feet", "ft", 1.0),
    Unit::new("cm", "m", 0.01),
    Unit::new("mm", "m", 0.001),
];

/// The numbers of one group of messages, in time order within each vehicle.
pub struct Series {
    /// Seconds, by the best clock there is.
    pub t: Vec<f64>,
    /// Which unbroken stretch of which vehicle each message is in.
    pub stretch: Vec<usize>,
    pub cols: BTreeMap<String, Vec<f64>>,
    /// Each column's running total over time.
    totals: BTreeMap<String, Vec<f64>>,
}

/// How well a reading fits: windows tested, those within [`MOST`], and the median miss.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub tested: usize,
    pub fit: usize,
    pub median: f64,
}

impl Fit {
    /// From each window's miss, and whether it ran more north-south than east-west. The median
    /// is the worse of the two kinds' own, so a reading wrong one way never hides behind a flight
    /// that went mostly the other.
    fn of(misses: &[(bool, f64)]) -> Fit {
        let median = |way: bool| {
            let mut m: Vec<f64> = misses.iter().filter(|(w, _)| *w == way).map(|(_, m)| *m).collect();
            let half = m.len() / 2;
            (!m.is_empty()).then(|| *m.select_nth_unstable_by(half, f64::total_cmp).1)
        };
        Fit {
            tested: misses.len(),
            fit: misses.iter().filter(|(_, m)| *m <= MOST).count(),
            median: [median(true), median(false)].into_iter().flatten().reduce(f64::max).unwrap_or(f64::INFINITY),
        }
    }
    fn holds(&self) -> bool {
        self.tested >= WINDOWS && self.median <= MEDIAN && self.fit * 5 >= self.tested * 4
    }
    fn open_beside(&self, best: f64) -> bool {
        self.median <= RIVAL.max(4.0 * best)
    }
}

/// Two fields read as a position.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub lat: String,
    pub lon: String,
    pub unit: Unit,
}

/// What a position's movement is measured against.
#[derive(Debug, Clone, PartialEq)]
pub enum Witness {
    /// Speeds towards north and east.
    NorthEast(String, String, Unit),
    /// A speed, and an angle read as the direction of travel.
    SpeedCourse(String, Unit, String, Unit),
    Speed(String, Unit),
}

/// One stretch of movement: from message `i` to message `j`, in metres north and east.
struct Window {
    i: usize,
    j: usize,
    north: f64,
    east: f64,
    /// The length of the path between them, in four legs.
    path: f64,
}

impl Window {
    fn metres(&self) -> f64 {
        self.north.hypot_(self.east)
    }
    /// It ran more north-south than east-west.
    fn north_south(&self) -> bool {
        self.north.abs() >= self.east.abs()
    }
}

trait Hypot {
    fn hypot_(self, other: f64) -> f64;
}
impl Hypot for f64 {
    /// From IEEE basic operations only: libm's `hypot` may differ between platforms.
    fn hypot_(self, other: f64) -> f64 {
        (self * self + other * other).sqrt()
    }
}

struct Track {
    windows: Vec<Window>,
    /// The track changed direction, and ran both north-south and east-west, so swapped axes
    /// would show.
    turned: bool,
    at: Vec<(f64, f64)>,
}

fn between(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let (_, cos) = sin_cos((a.0 + b.0) / 2.0);
    let lon = (b.1 - a.1 + 540.0).rem_euclid(360.0) - 180.0;
    ((b.0 - a.0) * M_PER_DEG, lon * M_PER_DEG * cos)
}

/// Whether two positions may be `metres` apart. Cheap: a degree is never longer than [`M_PER_DEG`].
fn far(a: (f64, f64), b: (f64, f64), metres: f64) -> bool {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() >= metres / M_PER_DEG
}

/// Up to [`STARTS`] indices spread over `0..n`.
fn starts(n: usize) -> impl Iterator<Item = usize> {
    (0..n).step_by(n.div_ceil(STARTS).max(1))
}

impl Series {
    pub fn new(t: Vec<f64>, stretch: Vec<usize>, cols: BTreeMap<String, Vec<f64>>) -> Series {
        let mut s = Series { t, stretch, cols, totals: BTreeMap::new() };
        s.totals = s.cols.iter().map(|(p, v)| (p.clone(), s.total(|i| v[i]))).collect();
        s
    }

    /// A running total of `v` over time, by the trapezoid rule, per vehicle stretch.
    fn total(&self, v: impl Fn(usize) -> f64) -> Vec<f64> {
        let mut sum = 0.0;
        (0..self.t.len())
            .map(|i| {
                if i > 0 && self.stretch[i] == self.stretch[i - 1] {
                    sum += (v(i) + v(i - 1)) / 2.0 * (self.t[i] - self.t[i - 1]).max(0.0);
                }
                sum
            })
            .collect()
    }

    /// The positions two fields give, and its windows, if they could be a position at all: in
    /// range, and never faster than `limit` m/s.
    fn track(&self, p: &Place, limit: f64) -> Option<Track> {
        let size = p.unit.size();
        let (lat, lon) = (self.cols.get(&p.lat)?, self.cols.get(&p.lon)?);
        let at: Vec<(f64, f64)> = lat.iter().zip(lon).map(|(a, b)| (a * size, b * size)).collect();
        if at.iter().any(|(a, b)| a.abs() > 90.0 || b.abs() > 180.0) {
            return None;
        }
        // Both exactly 0 is a source that has no position yet.
        let known = |i: usize| at[i] != (0.0, 0.0);
        let (mut steps, mut leaps, mut from) = (0usize, 0usize, 0usize);
        for i in 1..at.len() {
            if self.stretch[i] != self.stretch[from] || !known(from) {
                from = i;
            } else if known(i) && self.t[i] - self.t[from] >= 1.0 {
                let (n, e) = between(at[from], at[i]);
                steps += 1;
                leaps += usize::from(n.hypot_(e) > limit * (self.t[i] - self.t[from]) + 50.0);
                from = i;
            }
        }
        if steps == 0 || leaps * 100 > steps {
            return None;
        }
        let windows = |metres: f64| -> Vec<Window> {
            starts(at.len())
                .filter(|&i| known(i))
                .filter_map(|i| {
                    (i + 1..at.len())
                        .take_while(|&j| self.stretch[j] == self.stretch[i])
                        .filter(|&j| known(j) && self.t[j] - self.t[i] >= 2.0 && far(at[i], at[j], metres))
                        .map(|j| (j, between(at[i], at[j])))
                        .find(|(_, (n, e))| n.hypot_(*e) >= metres)
                        .map(|(j, (north, east))| {
                            let corner = |k: usize| at[i + (j - i) * k / 4];
                            let legs = (0..4).map(|k| between(corner(k), corner(k + 1)));
                            Window { i, j, north, east, path: legs.map(|(n, e)| n.hypot_(e)).sum() }
                        })
                })
                .collect()
        };
        let apart = |w: &[Window]| {
            let mut end = 0;
            w.iter()
                .filter(|w| {
                    w.i >= end && {
                        end = w.j;
                        true
                    }
                })
                .count()
        };
        let windows =
            DISTANCES_M.into_iter().map(windows).find(|w| w.len() >= WINDOWS && apart(w) >= APART).unwrap_or_default();
        let along = |f: fn(&Window) -> f64| {
            windows.iter().filter(|w| f(w).abs() >= 0.3 * w.metres()).count() * 10 >= windows.len()
        };
        // Two counters going up steadily also make a straight line at a steady speed.
        let heading = windows.iter().fold((0.0, 0.0), |(n, e), w| (n + w.north / w.metres(), e + w.east / w.metres()));
        let bent = heading.0.hypot_(heading.1) <= 0.8 * windows.len() as f64;
        let turned = !windows.is_empty() && bent && along(|w| w.north) && along(|w| w.east);
        Some(Track { windows, turned, at })
    }

    /// How far a witness is from the movement `track` shows.
    fn fit(&self, track: &Track, witness: &Witness) -> Option<Fit> {
        let misses = match witness {
            Witness::NorthEast(n, e, u) => self.vector(track, self.totals.get(n)?, self.totals.get(e)?, u.size()),
            Witness::SpeedCourse(s, u, c, a) => {
                let (s, c) = (self.cols.get(s)?, self.cols.get(c)?);
                let at = |i: usize| {
                    let (sin, cos) = sin_cos(c[i] * a.size());
                    (s[i] * u.size() * cos, s[i] * u.size() * sin)
                };
                self.vector(track, &self.total(|i| at(i).0), &self.total(|i| at(i).1), 1.0)
            }
            Witness::Speed(s, u) => self.length(track, self.totals.get(s)?, u.size()),
        };
        Some(Fit::of(&misses))
    }

    fn vector(&self, track: &Track, north: &[f64], east: &[f64], unit: f64) -> Vec<(bool, f64)> {
        let miss = |w: &Window| {
            let (n, e) = ((north[w.j] - north[w.i]) * unit - w.north, (east[w.j] - east[w.i]) * unit - w.east);
            (w.north_south(), n.hypot_(e) / w.metres())
        };
        track.windows.iter().map(miss).collect()
    }

    /// The length of each window's path against a running total of speed.
    fn length(&self, track: &Track, total: &[f64], unit: f64) -> Vec<(bool, f64)> {
        let miss = |w: &Window| (w.north_south(), (w.path - (total[w.j] - total[w.i]) * unit).abs() / w.path);
        track.windows.iter().map(miss).collect()
    }

    fn places(&self, limit: f64) -> Vec<(Place, Track)> {
        let moving = |v: &[f64], u: Unit| {
            let (lo, hi) = v.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
            lo.abs().max(hi.abs()) * u.size() <= 180.0 && (hi - lo) * u.size() * M_PER_DEG >= 5.0
        };
        let mut out = Vec::new();
        for unit in ANGLES {
            let cols: Vec<&String> = self.cols.iter().filter(|(_, v)| moving(v, unit)).map(|(p, _)| p).collect();
            for lat in &cols {
                for lon in cols.iter().filter(|c| *c != lat) {
                    let p = Place { lat: (*lat).clone(), lon: (*lon).clone(), unit };
                    out.extend(self.track(&p, limit).filter(|t| !t.windows.is_empty()).map(|t| (p, t)));
                }
            }
        }
        out
    }

    /// Every pair of fields whose readings as speeds north and east are not far off.
    fn north_east(&self, track: &Track) -> Vec<(Witness, Fit)> {
        // Something that changes direction changes its speed both ways, so a constant is neither.
        let varies = |v: &[f64]| v.iter().any(|x| *x != v[0]);
        let totals: Vec<(&String, &Vec<f64>)> = self.totals.iter().filter(|(p, _)| varies(&self.cols[*p])).collect();
        let mut out = Vec::new();
        for unit in SPEEDS {
            let near = |axis: fn(&Window) -> f64| -> Vec<(&String, &Vec<f64>)> {
                let miss =
                    |total: &[f64], w: &Window| ((total[w.j] - total[w.i]) * unit.size() - axis(w)).abs() / w.metres();
                let off = |v: &[f64]| {
                    let misses: Vec<_> = track.windows.iter().map(|w| (w.north_south(), miss(v, w))).collect();
                    Fit::of(&misses).median
                };
                totals.iter().filter(|(_, v)| off(v) <= 0.3).copied().collect()
            };
            let (north, east) = (near(|w| w.north), near(|w| w.east));
            for (n, nt) in &north {
                for (e, et) in east.iter().filter(|(e, _)| e != n) {
                    let fit = Fit::of(&self.vector(track, nt, et, unit.size()));
                    out.push((Witness::NorthEast((*n).clone(), (*e).clone(), unit), fit));
                }
            }
        }
        out
    }

    fn speed(&self, track: &Track) -> Vec<(Witness, Fit)> {
        let mut out = Vec::new();
        for (p, _) in self.cols.iter().filter(|(_, v)| v.iter().all(|v| *v >= 0.0)) {
            for unit in SPEEDS {
                let fit = Fit::of(&self.length(track, &self.totals[p], unit.size()));
                if fit.median <= 0.3 {
                    out.push((Witness::Speed(p.clone(), unit), fit));
                }
            }
        }
        out
    }

    fn speed_course(&self, track: &Track, speeds: &[(Witness, Fit)]) -> Vec<(Witness, Fit)> {
        let mut out = Vec::new();
        for (w, _) in speeds {
            let Witness::Speed(s, unit) = w else { continue };
            for (c, angle) in self.angles().filter(|(c, _)| *c != s) {
                let w = Witness::SpeedCourse(s.clone(), *unit, c.clone(), angle);
                out.extend(self.fit(track, &w).map(|f| (w, f)));
            }
        }
        out
    }

    /// The velocity and the speed alone that come closest to the movement `track` shows.
    fn best(&self, track: &Track) -> [Option<(Witness, Fit)>; 2] {
        let speeds = self.speed(track);
        let vector = self.north_east(track).into_iter().chain(self.speed_course(track, &speeds));
        [best(vector), best(speeds)]
    }

    /// Every field that could be a direction, in every unit.
    fn angles(&self) -> impl Iterator<Item = (&String, Unit)> {
        self.cols.iter().flat_map(|(p, v)| {
            let fits = |u: &Unit| v.iter().all(|v| (-180.0..=360.0).contains(&(v * u.size())));
            let varies = v.iter().any(|x| *x != v[0]);
            HEADINGS.into_iter().filter(move |u| varies && fits(u)).map(move |u| (p, u))
        })
    }
}

/// What the movement settles for one group of messages.
#[derive(Debug, Clone, Default)]
pub struct Motion {
    /// Something that could be a position moved far enough both north-south and east-west.
    pub turned: bool,
    pub place: Option<Place>,
    /// Why there is no position.
    pub why: String,
    /// What proved the position, and how well.
    pub witness: Option<(Witness, Fit)>,
    /// The position read with latitude and longitude the other way round, if it can be.
    pub swapped: Option<Fit>,
    /// Every reading of two fields as speeds north and east that is not ruled out.
    pub velocity: Vec<(Witness, Fit)>,
    /// Fields that go up and down with the vehicle, when a proven velocity ties them to a climb.
    pub heights: Vec<(String, Unit)>,
    /// Fields that look like a speed over ground, and like a direction with how far off it runs.
    pub speeds: Vec<(String, Unit)>,
    pub directions: Vec<(String, Unit, f64)>,
}

impl Motion {
    /// The one reading of the velocity, once it holds and every other is ruled out.
    pub fn proven_velocity(&self) -> Option<&(Witness, Fit)> {
        match &self.velocity[..] {
            [one] if one.1.holds() => Some(one),
            _ => None,
        }
    }
}

struct Scored {
    place: Place,
    track: Track,
    /// The best velocity and the best speed alone, for a track that turned.
    best: [Option<(Witness, Fit)>; 2],
}

fn best(all: impl IntoIterator<Item = (Witness, Fit)>) -> Option<(Witness, Fit)> {
    all.into_iter().min_by(|a, b| a.1.median.total_cmp(&b.1.median))
}

/// Read a series every way there is, for a vehicle that never goes faster than `limit` m/s.
pub fn assess(s: &Series, limit: f64) -> Motion {
    let scored: Vec<Scored> = s
        .places(limit)
        .into_iter()
        .map(|(place, track)| {
            let best = if track.turned { s.best(&track) } else { [None, None] };
            Scored { place, track, best }
        })
        .collect();
    let turned = scored.iter().any(|c| c.track.turned);
    let none = |why: &str| Motion { turned, why: why.to_owned(), ..Motion::default() };
    let holds = |w: &Option<(Witness, Fit)>| w.as_ref().is_some_and(|(_, f)| f.holds());
    let by = |k: usize| {
        let holding = scored.iter().filter(|c| holds(&c.best[k]));
        let median = |c: &&Scored| c.best[k].as_ref().map_or(f64::INFINITY, |w| w.1.median);
        holding.min_by(|a, b| median(a).total_cmp(&median(b))).map(|c| (c, k))
    };
    let Some((won, k)) = by(0).or_else(|| by(1)) else {
        return none(if turned {
            "no two fields move the way any speed in the same message says they should"
        } else {
            "nothing that could be a position moved far enough, both north-south and east-west"
        });
    };
    let Some(witness) = won.best[k].clone() else { return none("") };
    let fields = |p: &Place| BTreeSet::from([p.lat.clone(), p.lon.clone()]);
    let own = fields(&won.place);
    let same = |c: &Scored| {
        let mut off: Vec<f64> =
            won.track.at.iter().zip(&c.track.at).map(|(a, b)| between(*a, *b)).map(|(n, e)| n.hypot_(e)).collect();
        off.sort_by(f64::total_cmp);
        off[off.len() * 19 / 20] <= 5.0
    };
    let near = |c: &Scored| {
        let (a, b) = (won.track.at[won.track.at.len() - 1], c.track.at[c.track.at.len() - 1]);
        (a.0 - b.0).abs() <= NEAR_DEG && (a.1 - b.1).abs() <= NEAR_DEG
    };
    let open = |w: &Option<(Witness, Fit)>| w.as_ref().is_some_and(|(_, f)| f.open_beside(witness.1.median));
    // The same two fields read another way are judged by what proved the first reading.
    let again = |c: &Scored| if c.track.turned { c.best[k].clone() } else { s.best(&c.track)[k].clone() };
    let rival = scored.iter().filter(|c| c.place != won.place).find(|c| {
        if fields(&c.place) == own {
            open(&again(c))
        } else {
            let apart = fields(&c.place).is_disjoint(&own);
            (c.best.iter().any(open) || apart && near(c)) && !same(c)
        }
    });
    if let Some(r) = rival {
        return none(&format!(
            "two readings could both be the position: {} and {} in {}, or {} and {} in {}",
            won.place.lat, won.place.lon, won.place.unit.label, r.place.lat, r.place.lon, r.place.unit.label
        ));
    }
    let mut velocity = s.north_east(&won.track);
    let top = best(velocity.iter().cloned()).map_or(f64::INFINITY, |(_, f)| f.median);
    // Nothing is a velocity if even the best pair does not hold.
    velocity.retain(|(_, f)| top <= MEDIAN && f.open_beside(top));
    let swapped = Place { lat: won.place.lon.clone(), lon: won.place.lat.clone(), unit: won.place.unit };
    let swapped = scored.iter().find(|c| c.place == swapped).and_then(|c| again(c).map(|w| w.1));
    let mut m = Motion {
        turned,
        place: Some(won.place.clone()),
        witness: Some(witness),
        swapped,
        velocity,
        ..Motion::default()
    };
    if let Some((Witness::NorthEast(n, e, unit), _)) = m.proven_velocity().cloned() {
        m.heights = s.heights(&[&own, &BTreeSet::from([n, e])], unit);
    } else if m.velocity.is_empty() {
        let speeds = s.speed(&won.track);
        let top = best(speeds.iter().cloned()).map_or(f64::INFINITY, |(_, f)| f.median);
        m.speeds = speeds
            .into_iter()
            .filter(|(_, f)| f.open_beside(top))
            .filter_map(|(w, _)| if let Witness::Speed(p, u) = w { Some((p, u)) } else { None })
            .collect();
        m.directions = s.directions(&won.track);
    }
    m
}

/// The same position and witness again, on messages the choice never saw.
pub fn confirm(s: &Series, place: &Place, witness: &Witness, limit: f64) -> Option<Fit> {
    s.fit(&s.track(place, limit)?, witness).filter(Fit::holds)
}

/// The velocity `n`, `e` read in every unit, for the record of what was ruled out.
pub fn units(s: &Series, place: &Place, n: &str, e: &str, limit: f64) -> Vec<(Unit, Fit)> {
    let Some(track) = s.track(place, limit) else { return vec![] };
    SPEEDS
        .into_iter()
        .filter_map(|u| Some((u, s.fit(&track, &Witness::NorthEast(n.to_owned(), e.to_owned(), u))?)))
        .collect()
}

impl Series {
    /// Fields that rise and fall as a climb rate, in the velocity's own unit, says they should.
    fn heights(&self, taken: &[&BTreeSet<String>], rate: Unit) -> Vec<(String, Unit)> {
        let free = || self.cols.iter().filter(|(p, _)| !taken.iter().any(|t| t.contains(*p)));
        let rates: Vec<(&String, &Vec<f64>)> = free().map(|(p, _)| (p, &self.totals[p])).collect();
        let mut out = Vec::new();
        for (p, v) in free() {
            for unit in HEIGHTS {
                let climb = |i: usize, j: usize| (v[j] - v[i]) * unit.size();
                let windows: Vec<(usize, usize)> = starts(v.len())
                    .filter_map(|i| {
                        (i + 1..v.len())
                            .take_while(|&j| self.stretch[j] == self.stretch[i] && self.t[j] - self.t[i] <= 60.0)
                            .find(|&j| climb(i, j).abs() >= 5.0)
                            .map(|j| (i, j))
                    })
                    .collect();
                let fits = |total: &[f64], sign: f64| {
                    let miss = |&(i, j): &(usize, usize)| {
                        (
                            climb(i, j) > 0.0,
                            (climb(i, j) - sign * (total[j] - total[i]) * rate.size()).abs() / climb(i, j).abs(),
                        )
                    };
                    let fit = Fit::of(&windows.iter().map(miss).collect::<Vec<_>>());
                    fit.tested >= WINDOWS / 2 && fit.median <= 2.0 * MEDIAN
                };
                if rates.iter().any(|(r, total)| *r != p && (fits(total, 1.0) || fits(total, -1.0))) {
                    out.push((p.clone(), unit));
                }
            }
        }
        out
    }

    /// Fields that turn with the direction of travel, and how many degrees off it they run.
    fn directions(&self, track: &Track) -> Vec<(String, Unit, f64)> {
        let mut out = Vec::new();
        for (p, unit) in self.angles() {
            let v = &self.cols[p];
            let (mut sin, mut cos) = (0.0, 0.0);
            for w in &track.windows {
                let travel = course(w.east, w.north).unwrap_or(0.0);
                let (s, c) = sin_cos(v[(w.i + w.j) / 2] * unit.size() - travel);
                (sin, cos) = (sin + s, cos + c);
            }
            if sin.hypot_(cos) >= 0.95 * track.windows.len() as f64 {
                let off = course(sin, cos).unwrap_or(0.0);
                out.push((p.clone(), unit, if off > 180.0 { off - 360.0 } else { off }));
            }
        }
        out
    }
}
