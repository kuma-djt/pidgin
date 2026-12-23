//! Where fixed sensors stand, declared by the operator. A radar or microphone array that never
//! reports its own position gets one from the ingest context, and every record made from it says
//! the position was `configured`, never `measured`.

use std::collections::BTreeMap;

use pidgin_core::Tri;
use pidgin_core::envelope::{Altitude, Position, Sensor};
use serde::Deserialize;

/// Each sensor's declared site, keyed by the record's `detection.sensor.id`. Loaded from the
/// ingest context's `sensor_sites`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(try_from = "BTreeMap<String, Site>")]
pub struct Sites(BTreeMap<String, Site>);

/// One surveyed site: WGS 84 decimal degrees, and a height that names what it is measured from.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Site {
    lat_deg: f64,
    lon_deg: f64,
    altitude: Option<SiteAltitude>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteAltitude {
    value_m: f64,
    reference: String,
}

impl TryFrom<BTreeMap<String, Site>> for Sites {
    type Error = String;

    fn try_from(sites: BTreeMap<String, Site>) -> Result<Sites, String> {
        for (id, s) in &sites {
            if !(-90.0..=90.0).contains(&s.lat_deg) || !(-180.0..=180.0).contains(&s.lon_deg) {
                return Err(format!("{id:?} is not at a latitude within 90 and a longitude within 180 degrees"));
            }
            if s.altitude.as_ref().is_some_and(|a| !matches!(a.reference.as_str(), "HAE" | "MSL" | "AGL")) {
                return Err(format!("{id:?} altitude reference is not HAE, MSL or AGL"));
            }
        }
        Ok(Sites(sites))
    }
}

impl Sites {
    /// The sensor `id` as a detection names it: with its declared position and altitude, or with
    /// the ID alone when the operator declared no site for it.
    pub fn sensor(&self, id: String) -> Sensor {
        let site = self.0.get(&id);
        let altitude = site
            .and_then(|s| s.altitude.as_ref())
            .map(|a| Altitude { value_m: a.value_m, reference: Tri::Present(a.reference.clone()) });
        Sensor {
            id: Tri::Present(id),
            position: site.map_or(Tri::Absent, |s| Tri::Present(Position { lat_deg: s.lat_deg, lon_deg: s.lon_deg })),
            position_source: site.map_or(Tri::Absent, |_| Tri::Present("configured".to_owned())),
            altitude: altitude.map_or(Tri::Absent, Tri::Present),
            heading: Tri::Absent,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Context;
    use serde_json::{Value, json};

    fn context(sites: Value) -> Result<Context, String> {
        let c = json!({"received_at": {"$unknown": true}, "marking": {}, "sensor_sites": sites});
        Context::from_json(&serde_json::to_vec(&c).unwrap())
    }

    #[test]
    fn a_declared_site_is_configured_and_an_undeclared_sensor_has_only_its_id() {
        let ctx = context(json!({
            "cat048:25/10": {"lat_deg": 45.5, "lon_deg": -16.25, "altitude": {"value_m": 210.5, "reference": "MSL"}},
            "batear:3": {"lat_deg": -1.0, "lon_deg": 180.0}
        }))
        .unwrap();
        let sensor = |id: &str| serde_json::to_value(ctx.sensor_sites.sensor(id.to_owned())).unwrap();
        assert_eq!(
            sensor("cat048:25/10"),
            json!({
                "id": "cat048:25/10",
                "position": {"lat_deg": 45.5, "lon_deg": -16.25},
                "position_source": "configured",
                "altitude": {"value_m": 210.5, "reference": "MSL"}
            })
        );
        assert_eq!(
            sensor("batear:3"),
            json!({
                "id": "batear:3",
                "position": {"lat_deg": -1.0, "lon_deg": 180.0},
                "position_source": "configured"
            })
        );
        assert_eq!(sensor("cat048:25/11"), json!({"id": "cat048:25/11"}));
    }

    #[test]
    fn a_site_that_cannot_be_read_is_an_error_not_a_guess() {
        for site in [
            json!({"lat_deg": 90.5, "lon_deg": 0.0}),
            json!({"lat_deg": 0.0, "lon_deg": -180.5}),
            json!({"lat_deg": 45.5}),
            json!({"lat_deg": 45.5, "lon_deg": 16.25, "alt_m": 210.5}),
            json!({"lat_deg": 45.5, "lon_deg": 16.25, "altitude": {"value_m": 210.5}}),
            json!({"lat_deg": 45.5, "lon_deg": 16.25, "altitude": {"value_m": 210.5, "reference": "FL"}}),
        ] {
            let err = context(json!({"cat048:25/10": site})).expect_err("rejected");
            assert!(err.starts_with("sensor_sites: "), "{err}");
        }
    }
}
