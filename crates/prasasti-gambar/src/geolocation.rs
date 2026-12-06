//! Geolocation enrichment from ExifTool `Geolocation.dat` databases.

use std::f64::consts::PI;
use std::fs;
use std::path::Path;

use crate::{Error, Group, Metadata, Tag, TagSelector, Value};

const EARTH_RADIUS_KM: f64 = 6371.0;

#[derive(Clone, Debug)]
struct CityEntry {
    lat_q: u32,
    lon_q: u32,
    country_idx: usize,
    region_idx: usize,
    subregion_idx: usize,
    timezone_idx: usize,
    feature_idx: usize,
    population: u64,
    city: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FeatureCode {
    code: String,
    description: Option<String>,
}

/// A parsed ExifTool `Geolocation.dat` city database (versions 1.02 and 1.03).
#[derive(Clone, Debug)]
pub struct GeolocationDatabase {
    cities: Vec<CityEntry>,
    countries: Vec<(String, String)>,
    regions: Vec<String>,
    subregions: Vec<String>,
    timezones: Vec<String>,
    feature_codes: Vec<FeatureCode>,
}

/// The resolved nearest-city enrichment fields for a coordinate pair.
#[derive(Clone, Debug, PartialEq)]
pub struct GeolocationMatch {
    pub city: String,
    pub region: String,
    pub subregion: String,
    pub country_code: String,
    pub country: String,
    pub timezone: String,
    pub feature_code: String,
    pub feature_type: Option<String>,
    pub population: u64,
    pub latitude: String,
    pub longitude: String,
    pub distance_km: f64,
    pub bearing: u16,
}

impl GeolocationDatabase {
    /// Loads a `Geolocation.dat` database from disk.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, Error> {
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    /// Parses a `Geolocation.dat` database from its raw bytes.
    pub fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        let mut cursor = 0usize;
        let header = read_line(data, &mut cursor)
            .ok_or(Error::InvalidContainer("missing Geolocation header"))?;
        let header = std::str::from_utf8(header)
            .map_err(|_| Error::InvalidContainer("invalid Geolocation header"))?;
        let rest = header
            .strip_prefix("Geolocation")
            .ok_or(Error::InvalidContainer("invalid Geolocation magic"))?;
        let (ver, count_str) = rest
            .split_once('\t')
            .ok_or(Error::InvalidContainer("invalid Geolocation header"))?;
        if ver != "1.02" && ver != "1.03" {
            return Err(Error::InvalidContainer("unsupported Geolocation version"));
        }
        let v102 = ver == "1.02";
        let expected_cities: usize = count_str
            .trim()
            .parse()
            .map_err(|_| Error::InvalidContainer("invalid Geolocation city count"))?;

        // Skip the `# <comment>` line.
        read_line(data, &mut cursor)
            .ok_or(Error::InvalidContainer("missing Geolocation comment"))?;

        let mut cities = Vec::with_capacity(expected_cities);
        loop {
            if is_section_marker(data, cursor, 1) {
                cursor += 6;
                break;
            }
            let start = cursor;
            while cursor < data.len() && (cursor - start < 13 || data[cursor] != b'\n') {
                cursor += 1;
            }
            if cursor >= data.len() || cursor - start < 13 {
                return Err(Error::InvalidContainer("truncated Geolocation city record"));
            }
            let rec = &data[start..cursor];
            cursor += 1; // skip '\n'

            let lt_hi = u32::from(u16::from_be_bytes([rec[0], rec[1]]));
            let f = rec[2];
            let ln_hi = u32::from(u16::from_be_bytes([rec[3], rec[4]]));
            let lat_q = (lt_hi << 4) | u32::from(f >> 4);
            let lon_q = (ln_hi << 4) | u32::from(f & 0x0f);

            let code = u32::from_be_bytes([rec[5], rec[6], rec[7], rec[8]]);
            let country_idx = (code >> 24) as usize;
            let region_idx = (code & 0x0fff) as usize;
            let exp = (code >> 20) & 0x0f;
            let n = u64::from((code >> 16) & 0x0f);
            let frac = u64::from((code >> 12) & 0x0f);
            let population = if exp == 0 {
                n
            } else {
                10u64
                    .checked_pow(exp - 1)
                    .map_or(u64::MAX, |scale| (n * 10 + frac).saturating_mul(scale))
            };

            let mut sn = u16::from_be_bytes([rec[9], rec[10]]) as usize;
            let mut tn = usize::from(rec[11]);
            let fn_byte = rec[12];
            if v102 {
                if sn & 0x8000 != 0 {
                    tn += 256;
                    sn &= 0x7fff;
                }
            } else if fn_byte & 0x80 != 0 {
                tn += 256;
            }
            let feature_idx = usize::from(fn_byte & 0x3f);
            let city = String::from_utf8_lossy(&rec[13..]).into_owned();
            cities.push(CityEntry {
                lat_q,
                lon_q,
                country_idx,
                region_idx,
                subregion_idx: sn,
                timezone_idx: tn,
                feature_idx,
                population,
                city,
            });
        }
        if cities.len() != expected_cities {
            return Err(Error::InvalidContainer("Geolocation city count mismatch"));
        }

        let raw_countries = read_string_section(data, &mut cursor, Some(2))?;
        let countries = raw_countries
            .into_iter()
            .map(|entry| {
                if entry.len() >= 2 {
                    let (cc, name) = entry.split_at(2);
                    (cc.to_owned(), name.to_owned())
                } else {
                    (entry, String::new())
                }
            })
            .collect();
        let regions = read_string_section(data, &mut cursor, Some(3))?;
        let subregions = read_string_section(data, &mut cursor, Some(4))?;
        let timezones = read_string_section(data, &mut cursor, None)?;
        let feature_codes = if cursor
            .checked_sub(6)
            .is_some_and(|at| is_section_marker(data, at, 5))
        {
            read_string_section(data, &mut cursor, Some(0))?
                .into_iter()
                .map(|line| match line.split_once(' ') {
                    Some((code, desc)) => FeatureCode {
                        code: code.to_owned(),
                        description: Some(desc.to_owned()),
                    },
                    None => FeatureCode {
                        code: line,
                        description: None,
                    },
                })
                .collect()
        } else {
            default_feature_codes()
        };

        Ok(Self {
            cities,
            countries,
            regions,
            subregions,
            timezones,
            feature_codes,
        })
    }

    /// Finds the nearest city in the database to `(lat_deg, lon_deg)`.
    pub fn lookup<'a>(&'a self, lat_deg: f64, lon_deg: f64) -> Option<GeolocationMatch> {
        if self.cities.is_empty() || !lat_deg.is_finite() || !lon_deg.is_finite() {
            return None;
        }
        let mut lat_q = (((lat_deg + 90.0) / 180.0 * f64::from(0x10_0000_u32) + 0.5).floor()
            as i64)
            & 0x0f_ffff;
        let lon_q = (((lon_deg + 180.0) / 360.0 * f64::from(0x10_0000_u32) + 0.5).floor() as i64)
            & 0x0f_ffff;
        if lat_q == 0 {
            lat_q = if lat_deg < 0.0 { 1 } else { 0x0f_ffff };
        }
        let lat_q = lat_q as u32;
        let lon_q = lon_q as u32;

        // Binary search by packed (lat_q, lon_q) order (database is latitude-sorted).
        let target_key = encode_coord_key(lat_q, lon_q);
        let pos = self
            .cities
            .partition_point(|c| encode_coord_key(c.lat_q, c.lon_q) <= target_key);
        let p0 = f64::from(lat_q) * PI / f64::from(0x10_0000_u32) - PI / 2.0;
        let t0 = f64::from(lon_q) * PI / f64::from(0x08_0000_u32) - PI;
        let cp0 = p0.cos();

        let mut min_dist_u = PI;
        let mut min_dist_c = f64::from(0x20_0000_u32);
        let mut best: Option<(&CityEntry, f64, f64, f64)> = None;

        // Scan outward from the binary search split point, matching Geolocation.pm.
        let mut consider = |entry: &'a CityEntry| -> bool {
            if f64::from(lat_q.abs_diff(entry.lat_q)) > min_dist_c {
                return false;
            }
            let (p1, t1, dist_u) = great_circle(p0, t0, cp0, entry);
            if dist_u <= min_dist_u {
                min_dist_u = dist_u;
                min_dist_c = min_dist_u * f64::from(0x20_0000_u32) / PI;
                best = Some((entry, p1, t1, dist_u));
            }
            true
        };
        for entry in self.cities[..pos].iter().rev() {
            if !consider(entry) {
                break;
            }
        }
        for entry in &self.cities[pos..] {
            if !consider(entry) {
                break;
            }
        }

        let (entry, p1, t1, dist_u) = best?;
        let (country_code, country) = self
            .countries
            .get(entry.country_idx)
            .cloned()
            .unwrap_or_default();
        let region = self
            .regions
            .get(entry.region_idx)
            .cloned()
            .unwrap_or_default();
        let subregion = self
            .subregions
            .get(entry.subregion_idx)
            .cloned()
            .unwrap_or_default();
        let timezone = self
            .timezones
            .get(entry.timezone_idx)
            .cloned()
            .unwrap_or_default();
        let feature = self.feature_codes.get(entry.feature_idx);
        let feature_code = feature
            .map(|f| f.code.clone())
            .unwrap_or_else(|| "Other".to_owned());
        let feature_type = feature.and_then(|f| f.description.clone());

        let km_str = format!("{:.2}", 2.0 * EARTH_RADIUS_KM * dist_u);
        let distance_km = km_str
            .parse::<f64>()
            .unwrap_or(2.0 * EARTH_RADIUS_KM * dist_u);
        let be = ((t1 - t0).sin() * (p1 - p0).cos())
            .atan2(cp0 * p1.sin() - p0.sin() * p1.cos() * (t1 - t0).cos());
        let bearing = ((be * 180.0 / PI + 360.5).floor() as i64).rem_euclid(360) as u16;

        let lat_out = format!(
            "{:.4}",
            f64::from(entry.lat_q) * 180.0 / f64::from(0x10_0000_u32) - 90.0
        );
        let lon_out = format!(
            "{:.4}",
            f64::from(entry.lon_q) * 360.0 / f64::from(0x10_0000_u32) - 180.0
        );

        Some(GeolocationMatch {
            city: entry.city.clone(),
            region,
            subregion,
            country_code,
            country,
            timezone,
            feature_code,
            feature_type,
            population: entry.population,
            latitude: lat_out,
            longitude: lon_out,
            distance_km,
            bearing,
        })
    }
}

fn encode_coord_key(lat_q: u32, lon_q: u32) -> [u8; 5] {
    let lt_hi = ((lat_q >> 4) as u16).to_be_bytes();
    let f = (((lat_q & 0x0f) << 4) | (lon_q & 0x0f)) as u8;
    let ln_hi = ((lon_q >> 4) as u16).to_be_bytes();
    [lt_hi[0], lt_hi[1], f, ln_hi[0], ln_hi[1]]
}

fn great_circle(p0: f64, t0: f64, cp0: f64, entry: &CityEntry) -> (f64, f64, f64) {
    let p1 = f64::from(entry.lat_q) * PI / f64::from(0x10_0000_u32) - PI / 2.0;
    let t1 = f64::from(entry.lon_q) * PI / f64::from(0x08_0000_u32) - PI;
    let sp = ((p1 - p0) / 2.0).sin();
    let st = ((t1 - t0) / 2.0).sin();
    let a = (sp * sp + cp0 * p1.cos() * st * st).clamp(0.0, 1.0);
    let dist_u = a.sqrt().atan2((1.0 - a).sqrt());
    (p1, t1, dist_u)
}

fn read_line<'a>(data: &'a [u8], cursor: &mut usize) -> Option<&'a [u8]> {
    if *cursor >= data.len() {
        return None;
    }
    let start = *cursor;
    while *cursor < data.len() && data[*cursor] != b'\n' {
        *cursor += 1;
    }
    let end = *cursor;
    if *cursor < data.len() {
        *cursor += 1;
    }
    Some(&data[start..end])
}

fn is_section_marker(data: &[u8], cursor: usize, code: u8) -> bool {
    data.get(cursor..cursor + 6)
        .is_some_and(|slice| slice == [0, 0, 0, 0, code, b'\n'])
}

fn read_string_section(
    data: &[u8],
    cursor: &mut usize,
    next_marker: Option<u8>,
) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    loop {
        if let Some(marker) = next_marker {
            if is_section_marker(data, *cursor, marker) {
                *cursor += 6;
                break;
            }
        } else if is_section_marker(data, *cursor, 5) || is_section_marker(data, *cursor, 0) {
            *cursor += 6;
            break;
        }
        let line = read_line(data, cursor)
            .ok_or(Error::InvalidContainer("truncated Geolocation table"))?;
        out.push(String::from_utf8_lossy(line).into_owned());
    }
    Ok(out)
}

fn default_feature_codes() -> Vec<FeatureCode> {
    [
        "Other", "PPL", "PPLA", "PPLA2", "PPLA3", "PPLA4", "PPLA5", "PPLC", "PPLCH", "PPLF",
        "PPLG", "PPLL", "PPLR", "PPLS", "STLMT", "PPLX",
    ]
    .into_iter()
    .map(|code| FeatureCode {
        code: code.to_owned(),
        description: None,
    })
    .collect()
}

fn extract_coordinates(metadata: &Metadata) -> Option<(f64, f64)> {
    let lat_tag = metadata
        .get(&TagSelector::qualified(Group::Composite, "GPSLatitude"))
        .or_else(|| metadata.get(&TagSelector::named("GPSLatitude")))?;
    let lon_tag = metadata
        .get(&TagSelector::qualified(Group::Composite, "GPSLongitude"))
        .or_else(|| metadata.get(&TagSelector::named("GPSLongitude")))?;
    let mut lat = lat_tag.value().as_f64()?;
    let mut lon = lon_tag.value().as_f64()?;
    if lat > 0.0
        && let Some(ref_tag) = metadata.get(&TagSelector::named("GPSLatitudeRef"))
        && ref_tag
            .value()
            .to_string()
            .trim()
            .to_ascii_uppercase()
            .starts_with('S')
    {
        lat = -lat;
    }
    if lon > 0.0
        && let Some(ref_tag) = metadata.get(&TagSelector::named("GPSLongitudeRef"))
        && ref_tag
            .value()
            .to_string()
            .trim()
            .to_ascii_uppercase()
            .starts_with('W')
    {
        lon = -lon;
    }
    Some((lat, lon))
}

/// Enriches `metadata` with `ExifTool` geolocation tags when GPS coordinates exist.
pub(crate) fn enrich(metadata: &mut Metadata, database: &GeolocationDatabase) {
    let Some((lat, lon)) = extract_coordinates(metadata) else {
        return;
    };
    let Some(found) = database.lookup(lat, lon) else {
        return;
    };
    let mut add = |name: &str, value: Value, display: Option<String>| {
        let mut tag = Tag::new(Group::ExifTool, name, value);
        tag.display = display;
        metadata.tags.push(tag);
    };
    add("GeolocationCity", Value::Text(found.city), None);
    if !found.region.is_empty() {
        add("GeolocationRegion", Value::Text(found.region), None);
    }
    if !found.subregion.is_empty() {
        add("GeolocationSubregion", Value::Text(found.subregion), None);
    }
    add(
        "GeolocationCountryCode",
        Value::Text(found.country_code),
        None,
    );
    if !found.country.is_empty() {
        add("GeolocationCountry", Value::Text(found.country), None);
    }
    if !found.timezone.is_empty() {
        add("GeolocationTimeZone", Value::Text(found.timezone), None);
    }
    add(
        "GeolocationFeatureCode",
        Value::Text(found.feature_code),
        None,
    );
    if let Some(feature_type) = found.feature_type
        && !feature_type.is_empty()
    {
        add("GeolocationFeatureType", Value::Text(feature_type), None);
    }
    add(
        "GeolocationPopulation",
        Value::Unsigned(found.population),
        None,
    );
    let pos_raw = format!("{} {}", found.latitude, found.longitude);
    let pos_display = format!("{}, {}", found.latitude, found.longitude);
    add(
        "GeolocationPosition",
        Value::Text(pos_raw),
        Some(pos_display),
    );
    let dist_display = format!("{:.2} km", found.distance_km);
    add(
        "GeolocationDistance",
        Value::Float(found.distance_km),
        Some(dist_display),
    );
    add(
        "GeolocationBearing",
        Value::Unsigned(u64::from(found.bearing)),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_db() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"Geolocation1.03\t1\n# synthetic test > 1000\n");
        let lat_q = (((40.4010 + 90.0) / 180.0 * f64::from(0x10_0000_u32) + 0.5).floor() as u32)
            & 0x0f_ffff;
        let lon_q = (((-3.7072 + 180.0) / 360.0 * f64::from(0x10_0000_u32) + 0.5).floor() as u32)
            & 0x0f_ffff;
        out.extend_from_slice(&encode_coord_key(lat_q, lon_q));
        // country=0, exp=4, n=3, frac=6 (3.6e4 = 36000), region=0
        let code: u32 = (4 << 20) | (3 << 16) | (6 << 12);
        out.extend_from_slice(&code.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // subregion 0
        out.push(0); // timezone 0
        out.push(1); // feature_idx 1
        out.extend_from_slice(b"Acacias\n");
        out.extend_from_slice(b"\0\0\0\0\x01\nESSpain\n");
        out.extend_from_slice(b"\0\0\0\0\x02\nMadrid\n");
        out.extend_from_slice(b"\0\0\0\0\x03\nProvincia de Madrid\n");
        out.extend_from_slice(b"\0\0\0\0\x04\nEurope/Madrid\n");
        out.extend_from_slice(b"\0\0\0\0\x05\nOther\nPPLX Section of Populated Place\n");
        out.extend_from_slice(b"\0\0\0\0\0\n");
        out
    }

    #[test]
    fn parses_synthetic_database_and_enriches_metadata() {
        let db = GeolocationDatabase::from_bytes(&synthetic_db()).unwrap();
        let mut meta = Metadata::default();
        meta.tags.push(Tag::new(
            Group::Composite,
            "GPSLatitude",
            Value::Float(40.400069),
        ));
        meta.tags.push(Tag::new(
            Group::Composite,
            "GPSLongitude",
            Value::Float(-3.714647),
        ));
        enrich(&mut meta, &db);
        assert_eq!(
            meta.get(&TagSelector::qualified(Group::ExifTool, "GeolocationCity"))
                .unwrap()
                .display_value(),
            "Acacias"
        );
        assert_eq!(
            meta.get(&TagSelector::qualified(
                Group::ExifTool,
                "GeolocationCountryCode"
            ))
            .unwrap()
            .display_value(),
            "ES"
        );
        assert_eq!(
            meta.get(&TagSelector::qualified(
                Group::ExifTool,
                "GeolocationPopulation"
            ))
            .unwrap()
            .value()
            .as_u64(),
            Some(36000)
        );
        assert_eq!(
            meta.get(&TagSelector::qualified(
                Group::ExifTool,
                "GeolocationFeatureType"
            ))
            .unwrap()
            .display_value(),
            "Section of Populated Place"
        );
    }

    #[test]
    fn matches_reference_geolocation_database_when_present() {
        let db_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../sandbox/exiftool-13.64/lib/Image/ExifTool/Geolocation.dat");
        if !db_path.is_file() {
            return;
        }
        let gps_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../sandbox/exiftool-13.64/t/images/GPS.jpg");
        let google_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../sandbox/exiftool-13.64/t/images/Google.jpg");

        let options = crate::ReadOptions {
            geolocation_database: Some(db_path),
            ..crate::ReadOptions::default()
        };

        let gps = crate::read_path(gps_path, &options).unwrap();
        assert_eq!(
            gps.get(&TagSelector::named("GeolocationCity"))
                .unwrap()
                .display_value(),
            "Prudhoe"
        );
        assert_eq!(
            gps.get(&TagSelector::named("GeolocationDistance"))
                .unwrap()
                .display_value(),
            "5.07 km"
        );
        assert_eq!(
            gps.get(&TagSelector::named("GeolocationBearing"))
                .unwrap()
                .value()
                .as_u64(),
            Some(114)
        );

        let google = crate::read_path(google_path, &options).unwrap();
        assert_eq!(
            google
                .get(&TagSelector::named("GeolocationCity"))
                .unwrap()
                .display_value(),
            "Acacias"
        );
        assert_eq!(
            google
                .get(&TagSelector::named("GeolocationPosition"))
                .unwrap()
                .display_value(),
            "40.4010, -3.7072"
        );
        assert_eq!(
            google
                .get(&TagSelector::named("GeolocationDistance"))
                .unwrap()
                .display_value(),
            "0.65 km"
        );
        assert_eq!(
            google
                .get(&TagSelector::named("GeolocationBearing"))
                .unwrap()
                .value()
                .as_u64(),
            Some(82)
        );
    }
}
