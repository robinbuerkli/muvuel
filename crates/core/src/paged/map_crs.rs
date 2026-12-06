use proj4rs::{Proj, transform::transform};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, f64::consts::PI, sync::OnceLock};

const EARTH_RADIUS: f64 = 6_378_137.0;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum MapCrs {
    Legacy(LegacyMapCrs),
    Epsg(u32),
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
pub enum LegacyMapCrs {
    #[serde(rename = "wgs84")]
    Wgs84,
    #[serde(rename = "epsg3857")]
    WebMercator,
}

impl MapCrs {
    pub(super) const WGS84: Self = Self::Legacy(LegacyMapCrs::Wgs84);

    fn code(self) -> u32 {
        match self {
            Self::Legacy(LegacyMapCrs::Wgs84) => 4326,
            Self::Legacy(LegacyMapCrs::WebMercator) => 3857,
            Self::Epsg(code) => code,
        }
    }

    pub(super) fn declaration(name: &str) -> Option<Self> {
        if matches!(
            name,
            "OGC:CRS84"
                | "CRS:84"
                | "urn:ogc:def:crs:OGC:1.3:CRS84"
                | "http://www.opengis.net/def/crs/OGC/1.3/CRS84"
        ) {
            return Some(Self::WGS84);
        }
        let epsg = name
            .strip_prefix("EPSG:")
            .or_else(|| name.strip_prefix("urn:ogc:def:crs:EPSG::"))
            .or_else(|| name.strip_prefix("http://www.opengis.net/def/crs/EPSG/0/"))
            .or_else(|| name.strip_prefix("https://www.opengis.net/def/crs/EPSG/0/"))?
            .parse()
            .ok()?;
        (matches!(epsg, 4326 | 3857) || definitions().contains_key(&epsg))
            .then_some(Self::Epsg(epsg))
    }

    pub(super) fn agrees_with(self, chosen: Self, manual: bool) -> bool {
        if manual {
            self.code() == chosen.code()
        } else {
            self == Self::WGS84
        }
    }
}

#[derive(Deserialize)]
struct Definition {
    code: u32,
    definition: &'static str,
}

fn definitions() -> &'static HashMap<u32, &'static str> {
    static CATALOG: OnceLock<HashMap<u32, &'static str>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let rows: Vec<Definition> = serde_json::from_str(include_str!("../../data/map-crs.json"))
            .expect("Bundled map CRS definitions must be valid");
        rows.into_iter()
            .map(|row| (row.code, row.definition))
            .collect()
    })
}

pub(super) struct MapProjection {
    code: u32,
    projection: Option<(Proj, Proj)>,
    utm: bool,
}

impl MapProjection {
    pub(super) fn new(crs: MapCrs) -> Option<Self> {
        let code = crs.code();
        if matches!(code, 4326 | 3857) {
            return Some(Self {
                code,
                projection: None,
                utm: false,
            });
        }
        let definition = definitions().get(&code)?;
        Some(Self {
            code,
            projection: Some((
                Proj::from_proj_string(definition).ok()?,
                Proj::from_proj_string("+proj=longlat +datum=WGS84").ok()?,
            )),
            utm: definition.starts_with("+proj=utm "),
        })
    }

    pub(super) fn project(&self, x: f64, y: f64) -> Option<[f64; 2]> {
        let [longitude, latitude] = if let Some((source, target)) = &self.projection {
            if self.utm && (!(0.0..=1_000_000.0).contains(&x) || !(0.0..=10_000_000.0).contains(&y))
            {
                return None;
            }
            let mut point = if source.is_latlong() {
                geographic(x, y)?;
                (x.to_radians(), y.to_radians(), 0.0)
            } else {
                (x, y, 0.0)
            };
            transform(source, target, &mut point).ok()?;
            [point.0.to_degrees(), point.1.to_degrees()]
        } else if self.code == 3857 {
            let max_x = PI * EARTH_RADIUS;
            let max_y = EARTH_RADIUS * 85.06_f64.to_radians().tan().asinh();
            if x.abs() > max_x + 1e-8 || y.abs() > max_y + 1e-8 {
                return None;
            }
            [
                (x / EARTH_RADIUS).to_degrees().clamp(-180.0, 180.0),
                (y / EARTH_RADIUS).sinh().atan().to_degrees(),
            ]
        } else {
            [x, y]
        };
        geographic(longitude, latitude)
    }
}

pub(super) fn geographic(longitude: f64, latitude: f64) -> Option<[f64; 2]> {
    ((-180.0..=180.0).contains(&longitude) && (-90.0..=90.0).contains(&latitude))
        .then_some([longitude, latitude])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_system_can_be_initialized_offline() {
        for &code in definitions().keys() {
            assert!(
                MapProjection::new(MapCrs::Epsg(code)).is_some(),
                "EPSG:{code}"
            );
        }
        assert!(MapProjection::new(MapCrs::Epsg(999999)).is_none());
    }

    #[test]
    fn matches_proj_reference_points() {
        for (code, x, y, longitude, latitude) in [
            (2056, 2600000.0, 1200000.0, 7.4386324209, 46.9510827719),
            (21781, 600000.0, 200000.0, 7.4386324209, 46.9510827719),
            (32632, 500000.0, 0.0, 9.0, 0.0),
            (32732, 500000.0, 10000000.0, 9.0, 0.0),
            (2193, 1600000.0, 10000000.0, 173.0, 0.0),
            (9377, 5000000.0, 2000000.0, -73.0, 4.0),
        ] {
            let [actual_x, actual_y] = MapProjection::new(MapCrs::Epsg(code))
                .unwrap()
                .project(x, y)
                .unwrap();
            assert!(
                (actual_x - longitude).abs() < 1e-6,
                "EPSG:{code}: {actual_x}"
            );
            assert!(
                (actual_y - latitude).abs() < 1e-6,
                "EPSG:{code}: {actual_y}"
            );
        }
    }
}
