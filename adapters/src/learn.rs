//! The unseen-feed loop: work out how to read a JSON feed nobody has written an adapter for, from
//! a recording of it, and save the reading as a mapping [`crate::mapped`] runs.
//!
//! Every pair of fields is tried as a position in every scale, and every field as a speed, a
//! direction or a clock in every unit; what does not fit how the thing moved is dropped
//! ([`motion`]). More of the recording is read, thirty seconds at a time, until nothing new is
//! settled. The last third is kept aside and has to agree. No field's name is ever read, and a
//! reading with a known look-alike is never called proven, however well it fits.
//!
//! No clock, no randomness: the same recording gives the same mapping and report.

pub mod motion;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use pidgin_core::declaration::{
    CastTo, Check, DECLARATION_VERSION, Evidence, Field, Hypothesis, MappingId, ProposedBy, Reading, SourceSpec,
    Status, TargetSpec, Transform, Verdict,
};
use pidgin_core::{Declaration, Instant, Registry, Tri, admit};
use serde::Deserialize;
use serde_json::Value;

use crate::mapped::{FORMAT, Mapped, MarkingTerms, leaves, shape};
use crate::{Adapter, Context, Decoded};
use motion::{Fit, Motion, Place, Series, Unit, Witness};

/// Seconds of recording added each round.
const ROUND_S: f64 = 30.0;
/// Rounds in a row that settle nothing new before the loop stops. They count only once the thing
/// has moved both ways, since nothing can be settled before.
const STALLED: usize = 3;
/// Seconds of recording the loop reads at most.
const MOST_S: f64 = 600.0;
/// A clock in the feed keeps this close to the arrival times, in seconds, over at least `CLOCK_S`.
const JITTER_S: f64 = 0.5;
const CLOCK_S: f64 = 20.0;
/// And is the time of day only when it is this close to them.
const NOW_S: f64 = 2.0;
/// The targets a mapping can be saved without, by the operator's choice. Position is never one.
pub const MAY_LEAVE_OUT: &[&str] = &["space.speed", "space.course", "time.observed_at"];

/// One line of a recording.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub received_at: Instant,
    pub message: Value,
}

impl Recorded {
    /// Read `{"received_at": {"s": .., "ns": ..}, "message": {..}}`.
    pub fn from_json(line: &[u8]) -> Result<Recorded, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct At {
            s: u64,
            ns: u32,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Line {
            received_at: At,
            message: Value,
        }
        let Line { received_at: At { s, ns }, message } = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        let received_at = Instant::new(s, ns).ok_or("received_at is not a time")?;
        Ok(Recorded { received_at, message })
    }
}

/// What only the operator can say about a feed.
pub struct Operator<'a> {
    pub name: &'a str,
    /// One of [`pidgin_core::declaration::TRACKS`].
    pub tracks: &'a str,
    /// Its marking goes on every record.
    pub context: &'a Context,
    /// The field that says which vehicle a message is about, when there is more than one.
    pub id: Option<&'a str>,
    /// Of [`MAY_LEAVE_OUT`].
    pub leave_out: BTreeSet<&'a str>,
}

/// What the loop came to: a one-page report, and the mapping unless there is none to save.
pub struct Learned {
    pub report: String,
    pub mapping: Option<Vec<u8>>,
}

/// The fastest each kind of thing goes, in metres a second, with room to spare.
fn limit(tracks: &str) -> f64 {
    match tracks {
        "ground" => 100.0,
        "sea-surface" | "subsurface" => 60.0,
        "space" => 12_000.0,
        _ => 1000.0,
    }
}

fn seconds(at: Instant) -> f64 {
    at.s as f64 + f64::from(at.ns) * 1e-9
}

/// The messages of one shape.
struct Group<'a> {
    shape: String,
    /// The numbers and the strings, by pointer, one value a message.
    numbers: BTreeMap<String, Vec<f64>>,
    strings: BTreeMap<String, Vec<&'a str>>,
    /// Every pointer.
    pointers: Vec<String>,
    messages: Vec<&'a Recorded>,
    /// Which vehicle each message is about.
    about: Vec<String>,
}

impl<'a> Group<'a> {
    fn new(shape: String, messages: Vec<&'a Recorded>, id: Option<&str>) -> Group<'a> {
        let mut g = Group {
            shape,
            numbers: BTreeMap::new(),
            strings: BTreeMap::new(),
            pointers: messages.first().map(|m| leaves(&m.message).into_keys().collect()).unwrap_or_default(),
            about: messages
                .iter()
                .map(|m| id.and_then(|p| m.message.pointer(p)).map_or(String::new(), Value::to_string))
                .collect(),
            messages,
        };
        for m in &g.messages {
            for (p, v) in leaves(&m.message) {
                match v {
                    Value::Number(n) => g.numbers.entry(p).or_default().push(n.as_f64().unwrap_or(f64::NAN)),
                    Value::String(s) => g.strings.entry(p).or_default().push(s),
                    _ => {}
                }
            }
        }
        g.numbers.retain(|_, v| v.iter().all(|n| n.is_finite()));
        g
    }

    /// The messages that arrived from `from` until `to`, each vehicle's together.
    fn between(&self, from: f64, to: f64) -> Part<'_> {
        let when = |i: &usize| (from..to).contains(&seconds(self.messages[*i].received_at));
        let mut at: Vec<usize> = (0..self.messages.len()).filter(when).collect();
        at.sort_by_key(|i| &self.about[*i]);
        Part { group: self, at }
    }
}

struct Part<'a> {
    group: &'a Group<'a>,
    at: Vec<usize>,
}

/// A field that keeps time: how far the arrival times run ahead of it, in seconds.
#[derive(Debug, Clone, PartialEq)]
struct Clock {
    field: String,
    unit: &'static str,
    ahead_s: f64,
}

impl Clock {
    fn is_now(&self) -> bool {
        self.ahead_s.abs() <= NOW_S
    }
}

impl Part<'_> {
    fn arrival(&self) -> Vec<f64> {
        self.at.iter().map(|i| seconds(self.group.messages[*i].received_at)).collect()
    }

    fn column(&self, p: &str) -> Vec<f64> {
        self.at.iter().map(|i| self.group.numbers[p][*i]).collect()
    }

    /// Runs of messages about one vehicle.
    fn vehicles(&self) -> Vec<std::ops::Range<usize>> {
        let about = |k: usize| &self.group.about[self.at[k]];
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        for k in 0..self.at.len() {
            match out.last_mut() {
                Some(r) if about(r.start) == about(k) => r.end = k + 1,
                _ => out.push(k..k + 1),
            }
        }
        out
    }

    /// Every field that keeps time with the arrivals for every vehicle, the steadiest first.
    fn clocks(&self) -> Vec<Clock> {
        let arrival = self.arrival();
        let vehicles = self.vehicles();
        let mut out = Vec::new();
        for field in self.group.numbers.keys() {
            let v = self.column(field);
            for unit in ["s", "ms", "us", "ns"] {
                let ahead = |k: usize| arrival[k] - v[k] * crate::mapped::unit(unit);
                let (mut long, mut jitter, mut worst) = (false, 0.0f64, 0.0f64);
                for r in &vehicles {
                    let (lo, hi) = r.clone().map(ahead).fold((f64::MAX, f64::MIN), |(l, h), a| (l.min(a), h.max(a)));
                    jitter = jitter.max(hi - lo);
                    worst = if lo.abs() > worst.abs() { lo } else { worst };
                    long |= arrival[r.end - 1] - arrival[r.start] >= CLOCK_S;
                }
                if long && jitter <= JITTER_S {
                    out.push((jitter, Clock { field: field.clone(), unit, ahead_s: worst }));
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|(_, c)| c).collect()
    }

    /// The numbers, timed by the feed's own clock when it has one.
    fn series(&self, clock: Option<&Clock>) -> Series {
        let t = clock.map_or_else(
            || self.arrival(),
            |c| self.column(&c.field).iter().map(|v| v * crate::mapped::unit(c.unit)).collect(),
        );
        let mut steps: Vec<f64> =
            self.vehicles().iter().flat_map(|r| r.clone().skip(1)).map(|k| t[k] - t[k - 1]).collect();
        steps.sort_by(f64::total_cmp);
        // A gap five times the usual wait says nothing about the movement inside it.
        let gap = steps.get(steps.len() / 2).map_or(0.0, |m| (5.0 * m).max(1.0));
        let mut stretch = vec![0; t.len()];
        for (n, r) in self.vehicles().into_iter().enumerate() {
            for k in r.clone() {
                let whole = k > r.start && (0.0..=gap).contains(&(t[k] - t[k - 1]));
                stretch[k] = if whole { stretch[k - 1] } else { k + n };
            }
        }
        let cols = self.group.numbers.keys().map(|p| (p.clone(), self.column(p))).collect();
        Series::new(t, stretch, cols)
    }
}

/// What one shape's messages settle so far.
struct Settled {
    motion: Motion,
    clocks: Vec<Clock>,
}

impl Settled {
    fn of(part: &Part, limit: f64) -> Settled {
        let clocks = part.clocks();
        Settled { motion: motion::assess(&part.series(clocks.first()), limit), clocks }
    }

    /// What there is to settle, for telling whether a round settled more.
    fn key(&self) -> (Option<&Place>, Vec<&Witness>, Vec<(&str, &str)>) {
        (
            self.motion.place.as_ref(),
            self.motion.velocity.iter().map(|(w, _)| w).collect(),
            self.now().iter().map(|c| (c.field.as_str(), c.unit)).collect(),
        )
    }

    /// The clocks that tell the time of day.
    fn now(&self) -> Vec<&Clock> {
        self.clocks.iter().filter(|c| c.is_now()).collect()
    }
}

/// One line of the report: a field, what it came to, and why.
enum Finding {
    /// Proven on this many messages, and how.
    Proven(usize, String),
    NotProven(String),
    /// More than one reading still fits: saving without it takes the operator's yes.
    Trouble(String),
}

/// Learn a mapping from a recording.
pub fn learn(recording: &[Recorded], op: &Operator, reg: &Registry) -> Learned {
    let mut report = format!("# {}: what Pidgin worked out\n\n", op.name);
    let mapping = match run(recording, op, reg, &mut report) {
        Ok(bytes) => Some(bytes),
        Err(why) => {
            let _ = writeln!(report, "**No mapping saved:** {why}");
            None
        }
    };
    Learned { report, mapping }
}

fn run(recording: &[Recorded], op: &Operator, reg: &Registry, report: &mut String) -> Result<Vec<u8>, String> {
    let terms = MarkingTerms::new(reg);
    let mut shapes: BTreeMap<String, Vec<&Recorded>> = BTreeMap::new();
    for m in recording {
        let leaves = leaves(&m.message);
        if let Some(p) = terms.find(&leaves) {
            return Err(format!(
                "`{p}` looks like a marking. Pidgin never guesses what a marking means, so a feed that carries them \
                 needs an adapter written from its documentation."
            ));
        }
        shapes.entry(shape(&leaves)).or_default().push(m);
    }
    let times = recording.iter().map(|m| seconds(m.received_at));
    let (start, end) = times.fold((f64::MAX, f64::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
    let has_id = |m: &[&Recorded]| op.id.is_none_or(|p| m.iter().all(|m| m.message.pointer(p).is_some()));
    let groups: Vec<Group> =
        shapes.into_iter().filter(|(_, m)| has_id(m)).map(|(s, m)| Group::new(s, m, op.id)).collect();
    if groups.is_empty() {
        return Err("no message in the recording has the field `--id` names, or there are no messages.".into());
    }
    let aside = start + (end - start) * 2.0 / 3.0;
    let limit = limit(op.tracks);

    // Guess, test, and read on while that settles more.
    let (mut until, mut stalled) = (start, 0);
    let mut settled: Vec<Settled> = Vec::new();
    while stalled < STALLED && until < aside.min(start + MOST_S) {
        until = (until + ROUND_S).min(aside);
        let now: Vec<Settled> = groups.iter().map(|g| Settled::of(&g.between(start, until), limit)).collect();
        let same = now.len() == settled.len() && now.iter().zip(&settled).all(|(a, b)| a.key() == b.key());
        stalled = if same && now.iter().any(|s| s.motion.turned) { stalled + 1 } else { 0 };
        settled = now;
    }
    let _ = writeln!(
        report,
        "Read {} messages of {} over {:.0} seconds: {:.0} seconds to work it out, the last {:.0} kept aside to \
         test the answer.\n",
        recording.len(),
        if groups.len() == 1 { "one shape".to_owned() } else { format!("{} shapes", groups.len()) },
        end - start,
        until - start,
        end - aside
    );

    // The kind of message that settles most, then fits best.
    let found = groups.iter().zip(&settled).filter(|(_, s)| s.motion.place.is_some());
    let rank = |s: &Settled| {
        let proven = usize::from(s.motion.proven_velocity().is_some()) * 2 + usize::from(s.now().len() == 1);
        (std::cmp::Reverse(proven), s.motion.witness.as_ref().map_or(f64::MAX, |(_, f)| f.median))
    };
    let order = |a: &Settled, b: &Settled| {
        let ((a, x), (b, y)) = (rank(a), rank(b));
        a.cmp(&b).then(x.total_cmp(&y))
    };
    let Some((group, settled)) = found.min_by(|(_, a), (_, b)| order(a, b)) else {
        let mut why: Vec<&Motion> = settled.iter().map(|s| &s.motion).collect();
        why.sort_by_key(|m| !m.turned);
        let why = why.first().map_or("", |m| m.why.as_str());
        return Err(format!(
            "no position is proven: {why}. Record again with the vehicle moving, with a turn or two, for a few minutes."
        ));
    };
    let tail = group.between(aside, f64::MAX);
    Draft { group, settled, tail, op, limit }.finish(reg, report)
}

struct Draft<'a> {
    group: &'a Group<'a>,
    settled: &'a Settled,
    /// The messages kept aside.
    tail: Part<'a>,
    op: &'a Operator<'a>,
    limit: f64,
}

fn reading<const N: usize>(pairs: [(&str, &str); N]) -> Reading {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
}

fn evidence(check: Check, hypothesis: &str, fit: (usize, usize), verdict: Verdict, detail: String) -> Evidence {
    Evidence {
        check,
        hypothesis: hypothesis.to_owned(),
        records_tested: fit.1 as u64,
        records_fit: fit.0 as u64,
        verdict,
        detail,
    }
}

fn kinematics(hypothesis: &str, f: &Fit, verdict: Verdict) -> Evidence {
    let detail = format!("half of the movements came within {:.1}% of the distance", f.median * 100.0);
    evidence(Check::Kinematics, hypothesis, (f.fit, f.tested), verdict, detail)
}

fn linear(unit: Unit) -> Vec<Transform> {
    if unit.scale == 1.0 { vec![] } else { vec![Transform::Linear { scale: unit.scale, offset: 0.0 }] }
}

fn field(target: &str, source: &[&str], declared: Reading, transforms: Vec<Transform>, status: Status) -> Field {
    Field {
        target: target.to_owned(),
        source: source.iter().map(|s| (*s).to_owned()).collect(),
        declared,
        transforms,
        hypotheses: vec![],
        evidence: vec![],
        status,
    }
}

/// `a` and `b`, in the report's words.
fn list(items: impl IntoIterator<Item = String>) -> String {
    items.into_iter().collect::<Vec<_>>().join(", ")
}

impl Draft<'_> {
    /// Test the answer on the messages kept aside, write the report, and give the mapping.
    fn finish(&self, reg: &Registry, report: &mut String) -> Result<Vec<u8>, String> {
        let m = &self.settled.motion;
        let (Some(place), Some((witness, _))) = (&m.place, &m.witness) else {
            return Err("no position is proven.".into());
        };
        let clock = self.settled.clocks.first();
        // Timed the way the choice was made, if the clock still keeps time.
        let kept = clock.filter(|c| self.tail.clocks().iter().any(|t| (&t.field, t.unit) == (&c.field, c.unit)));
        let series = self.tail.series(kept);
        let Some(fit) = motion::confirm(&series, place, witness, self.limit) else {
            return Err(format!(
                "`{}` and `{}` looked like the position, but the messages kept aside do not prove it: the vehicle \
                 hardly moved in them, or they disagree. Record again, moving until the end.",
                place.lat, place.lon
            ));
        };
        let mut fields = Vec::new();
        let mut findings = vec![("Position", self.position(place, witness, fit, &mut fields))];
        findings.extend(self.velocity(place, &series, &mut fields));
        findings.push(("Altitude", self.altitude(&mut fields)));
        findings.push(("Time", self.time(&mut fields)));
        let pinned = self.identity(&mut fields);
        let used: BTreeSet<&str> = fields
            .iter()
            .filter(|f| {
                matches!(f.target.as_str(), "space.position" | "time.observed_at")
                    || f.target == "identity.native_id" && self.op.id.is_some()
            })
            .flat_map(|f| f.source.iter().map(String::as_str))
            .collect();
        let passthrough: Vec<String> =
            self.group.pointers.iter().filter(|p| !used.contains(p.as_str())).cloned().collect();
        self.write(report, &findings, &fields, &pinned);

        let decl = Declaration {
            declaration_version: DECLARATION_VERSION.to_owned(),
            mapping: MappingId { id: format!("{}-to-pidgin", self.op.name), version: 1 },
            source: SourceSpec {
                system: self.op.name.to_owned(),
                format: FORMAT.to_owned(),
                public_spec: None,
                tracks: Some(self.op.tracks.to_owned()),
                schema_hash: self.group.shape.clone(),
            },
            target: TargetSpec { spec_version: pidgin_core::envelope::spec_version_for(false).to_owned() },
            default_marking: self.op.context.marking.clone(),
            fields,
            passthrough,
        };
        let mut bytes = serde_json::to_vec_pretty(&decl).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        let trouble: Vec<&str> = findings
            .iter()
            .filter(|(_, f)| matches!(f, Finding::Trouble(_)))
            .filter_map(|(name, _)| target(name))
            .filter(|t| !self.op.leave_out.contains(t))
            .collect();
        if !trouble.is_empty() {
            return Err(format!(
                "more than one reading of {} still fits. Record longer, with more turns, or save without by adding \
                 `--leave-out {}`.",
                trouble.join(" and "),
                trouble.join(",")
            ));
        }
        self.replay(&bytes, reg)?;
        let _ = writeln!(
            report,
            "**Saved.** All {} messages of this kind in the recording went through it. Nothing is sent until you start \
             it. If the feed changes shape, the changed messages are set aside: run `pidgin-learn` again.",
            self.group.messages.len()
        );
        Ok(bytes)
    }

    fn position(&self, place: &Place, witness: &Witness, fit: Fit, fields: &mut Vec<Field>) -> Finding {
        let declared =
            |order| reading([("datum", "WGS84"), ("axis_order", order), ("angle_unit", place.unit.declared)]);
        let mut f =
            field("space.position", &[&place.lat, &place.lon], declared("lat_lon"), linear(place.unit), Status::Tested);
        f.hypotheses = vec![Hypothesis {
            id: "swapped".into(),
            reading: declared("lon_lat"),
            basis: "latitude and longitude are often the other way round".into(),
            proposed_by: ProposedBy::Rule,
        }];
        f.evidence = vec![
            kinematics("declared", &fit, Verdict::Supports),
            match &self.settled.motion.swapped {
                Some(s) => kinematics("swapped", s, Verdict::Refutes),
                None => {
                    let detail = "out of range, faster than such a thing goes, or not moving".to_owned();
                    evidence(Check::Envelope, "swapped", (0, self.group.messages.len()), Verdict::Refutes, detail)
                }
            },
        ];
        fields.push(f);
        let against = match witness {
            Witness::NorthEast(n, e, u) => format!("`{n}` and `{e}` as speeds north and east in {}", u.label),
            Witness::SpeedCourse(s, u, c, _) => format!("`{s}` as a speed in {} towards `{c}`", u.label),
            Witness::Speed(s, u) => format!("`{s}` as a speed in {}", u.label),
        };
        Finding::Proven(
            self.tail.at.len(),
            format!(
                "`{}` is latitude and `{}` longitude, in {}. They move the way {against} says: within {:.1}% of the \
                 distance, half of the time",
                place.lat,
                place.lon,
                place.unit.label,
                fit.median * 100.0
            ),
        )
    }

    fn velocity(&self, place: &Place, series: &Series, fields: &mut Vec<Field>) -> [(&'static str, Finding); 2] {
        let m = &self.settled.motion;
        let both =
            |f: fn(String) -> Finding, speed: String, course: String| [("Speed", f(speed)), ("Course", f(course))];
        if let Some((w @ Witness::NorthEast(n, e, unit), _)) = m.proven_velocity() {
            let Some(fit) = motion::confirm(series, place, w, self.limit) else {
                let why = || "the messages kept aside do not agree with the rest".to_owned();
                return both(Finding::NotProven, why(), why());
            };
            let steps = || linear(*unit).into_iter().chain([Transform::NorthEastToSpeedCourse]).collect();
            let units = motion::units(series, place, n, e, self.limit);
            let mut speed = field("space.speed", &[n, e], reading([("unit", unit.declared)]), steps(), Status::Tested);
            speed.evidence.push(kinematics("declared", &fit, Verdict::Supports));
            for (u, f) in units.iter().filter(|(u, _)| u.scale == 1.0 && u.declared != unit.declared) {
                speed.hypotheses.push(Hypothesis {
                    id: u.declared.to_owned(),
                    reading: reading([("unit", u.declared)]),
                    basis: "a unit speeds are often written in".into(),
                    proposed_by: ProposedBy::Rule,
                });
                speed.evidence.push(kinematics(u.declared, f, Verdict::Refutes));
            }
            let declared = reading([("angle_unit", "deg"), ("reference", "true")]);
            let mut course = field("space.course", &[n, e], declared, steps(), Status::Tested);
            course.evidence.push(kinematics("declared", &fit, Verdict::Supports));
            for f in [speed, course] {
                if !self.op.leave_out.contains(f.target.as_str()) {
                    fields.push(f);
                }
            }
            let count = self.tail.at.len();
            let why = format!("From `{n}` and `{e}`, the speeds north and east in {}", unit.label);
            return [
                ("Speed", Finding::Proven(count, why.clone())),
                ("Course", Finding::Proven(count, format!("{why}, from true north"))),
            ];
        }
        if !m.velocity.is_empty() {
            let open = list(m.velocity.iter().filter_map(|(w, _)| match w {
                Witness::NorthEast(n, e, u) => Some(format!("`{n}` and `{e}` in {}", u.label)),
                _ => None,
            }));
            return both(
                Finding::Trouble,
                format!("more than one pair still fits as speeds north and east: {open}"),
                "the same pairs".into(),
            );
        }
        let speeds = list(m.speeds.iter().map(|(p, u)| format!("`{p}` in {}", u.label)));
        let turns = list(
            m.directions
                .iter()
                .map(|(p, u, off)| format!("`{p}` in {} ({off:.0} degrees off the way it went, on average)", u.label)),
        );
        [
            (
                "Speed",
                Finding::NotProven(if speeds.is_empty() {
                    "nothing fits how fast it went".into()
                } else {
                    format!("{speeds} fits, but airspeed looks the same when there is no wind")
                }),
            ),
            (
                "Course",
                Finding::NotProven(if turns.is_empty() {
                    "nothing turns with the way it went".into()
                } else {
                    format!("{turns} fits, but heading, or a compass, looks the same")
                }),
            ),
        ]
    }

    fn altitude(&self, fields: &mut Vec<Field>) -> Finding {
        let heights = &self.settled.motion.heights;
        let declared = |u: &Unit| reading([("unit", u.declared), ("reference", "unknown")]);
        if let [(p, u)] = &heights[..] {
            fields.push(field("space.altitude", &[p], declared(u), linear(*u), Status::Proposed));
        }
        Finding::NotProven(if heights.is_empty() {
            "nothing could be tied to how it climbed".into()
        } else {
            format!(
                "{} climbs with it, but the feed cannot show whether that is above sea level, the ground or the \
                 ellipsoid",
                list(heights.iter().map(|(p, u)| format!("`{p}` in {}", u.label)))
            )
        })
    }

    fn time(&self, fields: &mut Vec<Field>) -> Finding {
        let held = self.tail.clocks();
        match &self.settled.now()[..] {
            [] => Finding::NotProven(self.settled.clocks.first().map_or_else(
                || "no field keeps time with the arrivals".into(),
                |c| {
                    let what = match c.ahead_s.abs() {
                        s if s < 86_400.0 => format!("{:.0} seconds off the time of arrival: another clock", c.ahead_s),
                        _ => "a time since some start".into(),
                    };
                    format!("`{}` counts time in {}, {what}", c.field, c.unit)
                },
            )),
            [c] if held.iter().any(|h| h.is_now() && (&h.field, h.unit) == (&c.field, c.unit)) => {
                let declared = reading([("epoch_unit", c.unit), ("zone", "UTC")]);
                let mut f = field("time.observed_at", &[&c.field], declared, vec![], Status::Tested);
                let n = self.tail.at.len();
                let detail = format!("stays within {JITTER_S} s of the arrival times, {:.1} s behind", c.ahead_s);
                f.evidence.push(evidence(Check::Corroboration, "declared", (n, n), Verdict::Supports, detail));
                if !self.op.leave_out.contains("time.observed_at") {
                    fields.push(f);
                }
                Finding::Proven(n, format!("`{}` is the time in {} since 1970, UTC", c.field, c.unit))
            }
            [c] => Finding::NotProven(format!("`{}` kept the time at first, then did not", c.field)),
            more => Finding::Trouble(format!(
                "more than one field tells the time: {}",
                list(more.iter().map(|c| format!("`{}` in {}", c.field, c.unit)))
            )),
        }
    }

    /// Who the messages are about: the operator's field, or one track named for the feed. Then
    /// every word and whole number that never changed is held to, so another vehicle's messages
    /// are set aside instead of joining this one's track. Gives those fields.
    fn identity(&self, fields: &mut Vec<Field>) -> Vec<String> {
        if let Some(id) = self.op.id {
            let steps = vec![Transform::Cast { to: CastTo::String }];
            fields.push(field("identity.native_id", &[id], Reading::new(), steps, Status::Declared));
        }
        let messages = &self.group.messages;
        let held: Vec<(&str, String)> = self
            .group
            .pointers
            .iter()
            .filter(|p| Some(p.as_str()) != self.op.id)
            .filter_map(|p| {
                let first = messages[0].message.pointer(p)?;
                let text = match first {
                    Value::String(s) => s.clone(),
                    // A 0 is as often a field nobody fills in, and with an ID there are several vehicles.
                    Value::Number(n) if self.op.id.is_none() && n.as_i64().is_some_and(|n| n != 0) => n.to_string(),
                    _ => return None,
                };
                messages.iter().all(|m| m.message.pointer(p) == Some(first)).then_some((p.as_str(), text))
            })
            .collect();
        if held.is_empty() {
            return vec![];
        }
        let source: Vec<&str> = held.iter().map(|(p, _)| *p).collect();
        let key = held.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join("/");
        let join = (held.len() > 1).then(|| Transform::Join { separator: "/".into() });
        let lookup = Transform::Lookup { table: BTreeMap::from([(key, "track".to_owned())]) };
        let steps = join.into_iter().chain([lookup]).collect();
        let mut f = field("identity.kind", &source, Reading::new(), steps, Status::Tested);
        let (n, detail) = (messages.len(), "the same in every message".to_owned());
        f.evidence.push(evidence(Check::Distribution, "declared", (n, n), Verdict::Supports, detail));
        fields.push(f);
        source.into_iter().map(str::to_owned).collect()
    }

    fn write(&self, report: &mut String, findings: &[(&str, Finding)], fields: &[Field], pinned: &[String]) {
        let proven = findings.iter().filter(|(_, f)| matches!(f, Finding::Proven(..))).count();
        let _ = writeln!(report, "**{proven} of {} fields proven.**\n", findings.len());
        let mut named: BTreeSet<&str> = fields.iter().flat_map(|f| f.source.iter().map(String::as_str)).collect();
        let m = &self.settled.motion;
        named.extend(m.heights.iter().map(|(p, _)| p.as_str()));
        named.extend(m.speeds.iter().map(|(p, _)| p.as_str()));
        named.extend(m.directions.iter().map(|(p, ..)| p.as_str()));
        named.extend(self.settled.clocks.first().map(|c| c.field.as_str()));
        for (name, f) in findings {
            let left = target(name).is_some_and(|t| self.op.leave_out.contains(t));
            let left = if left { " Left out, as you asked." } else { "" };
            let _ = match f {
                Finding::Proven(n, how) => {
                    writeln!(report, "- **{name}: proven** on {n} messages kept aside. {how}.{left}")
                }
                Finding::NotProven(why) | Finding::Trouble(why) => {
                    writeln!(report, "- **{name}: not proven.** {why}. Goes to TAK as unknown.{left}")
                }
            };
        }
        let others: Vec<String> =
            self.group.pointers.iter().filter(|p| !named.contains(p.as_str())).map(|p| format!("`{p}`")).collect();
        let _ = writeln!(
            report,
            "- **No match found:** {} other fields{}{}. Kept in the record, not shown in TAK.\n",
            others.len(),
            if others.is_empty() { "" } else { ": " },
            others.join(", ")
        );
        let _ = match self.op.id {
            Some(id) => writeln!(report, "**Whose track:** one for each `{id}`, as you said.\n"),
            None => writeln!(
                report,
                "**Whose track:** every message makes one track, named {}. If the feed carries more than one vehicle, \
                 say which field tells them apart with `--id`.\n",
                self.op.name
            ),
        };
        if !pinned.is_empty() {
            let _ = writeln!(
                report,
                "**Held to what was seen:** {} never changed. A message where one does is set aside, since it may be \
                 about something else.\n",
                list(pinned.iter().map(|p| format!("`{p}`")))
            );
        }
        let _ = writeln!(
            report,
            "**From you, not worked out:** it tracks {} things, and every record carries the marking {}.\n",
            self.op.tracks, self.op.context.marking
        );
        let _ = writeln!(
            report,
            "**What this does not prove:** that the vehicle is really where the feed says, that every position is not \
             off by the same amount, that the time is when it was measured and not when it was sent, whose vehicle it \
             is, or that the feed will do the same tomorrow.\n"
        );
    }

    /// Every message of the kind, through the saved mapping and the core's own checks.
    fn replay(&self, mapping: &[u8], reg: &Registry) -> Result<(), String> {
        let mapped = Mapped::from_json(mapping, reg).map_err(|r| format!("the mapping does not load: {r:?}"))?;
        for m in &self.group.messages {
            let ctx = Context { received_at: Tri::Present(m.received_at), ..self.op.context.clone() };
            let src = m.message.to_string();
            let units = mapped.decode(src.as_bytes(), &ctx).map_err(|r| format!("a message was refused: {r:?}"))?;
            for u in units {
                let Decoded::Envelope(env) = u else { return Err("a message made no record".into()) };
                let env = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
                let outcome = admit(&env, reg);
                if !outcome.is_accepted() {
                    return Err(format!("a record was refused: {:?}", outcome.reasons()));
                }
            }
        }
        Ok(())
    }
}

/// The target a line of the report is about, when it may be left out.
fn target(name: &str) -> Option<&'static str> {
    Some(match name {
        "Speed" => "space.speed",
        "Course" => "space.course",
        "Time" => "time.observed_at",
        _ => return None,
    })
}
