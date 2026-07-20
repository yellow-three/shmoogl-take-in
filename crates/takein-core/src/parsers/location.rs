//! Location History / Timeline parser — normalizes the three incompatible
//! Google schemas (docs/FORMATS.md §3) into one model:
//!
//!   Records.json            {"locations": …}         → loc_points (raw GPS)
//!   Semantic monthly files  {"timelineObjects": …}   → loc_visits + loc_trips
//!   Phone Timeline export   {"semanticSegments": …}  → all three tables
//!
//! Records.json can be hundreds of MB (grows with account age) — it is
//! stream-parsed with a serde DeserializeSeed, never held in memory whole.
//! Everything is written with INSERT OR IGNORE against natural-key unique
//! indexes so overlapping exports in one corpus don't double-count.
//!
//! While points stream through, they are also binned into `loc_heat`, a
//! multi-resolution web-mercator grid (HEAT_TIERS), so the map heatmap can be
//! answered by bbox lookup instead of scanning a million rows per pan.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::SourcePool;
use crate::util;
use anyhow::{Context, Result};
use rusqlite::{params, Connection, Transaction};
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

/// Heat grid tiers: cells-per-world-side = 2^z. 2^18 ≈ 150 m cells at the
/// equator (street level); 2^6 is continent level.
pub const HEAT_TIERS: &[u8] = &[6, 9, 12, 15, 18];
/// Flush the in-memory heat accumulator at this many cells (bounds memory on
/// pathological corpora — a long road trip is nearly all-unique fine cells).
const HEAT_FLUSH_AT: usize = 400_000;
/// Cap stored trip path points; beyond this the shape gain is invisible.
const MAX_TRIP_PATH: usize = 500;

pub fn parse(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    rep.send("location", &svc.display_name, 0, 0, "Reading location data…");
    let like = format!("{}/%", svc.root_path.replace('%', "\\%").replace('_', "\\_"));
    let files: Vec<(i64, i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, archive_id, entry_path, size FROM files
             WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\'",
        )?;
        let rows = stmt.query_map([&like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let total_size: i64 = files.iter().map(|(_, _, _, s)| s).sum();
    let leaf = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();

    // Route files to schema parsers. Buckets keep counts for health notes.
    let mut records_files: Vec<(i64, String, i64)> = Vec::new(); // archive, path, size
    let mut semantic_files: Vec<(i64, String)> = Vec::new();
    let mut phone_files: Vec<(i64, String)> = Vec::new();
    let mut semantic_years: Vec<String> = Vec::new();

    for (_fid, archive_id, path, size) in &files {
        let l = leaf(path);
        match l.as_str() {
            "Records.json" if *size > 2 => {
                records_files.push((*archive_id, path.clone(), *size));
            }
            "Timeline.json" | "location-history.json" => {
                // Confirm the phone-export schema by sniffing; the name alone
                // is not proof (localization, user renames).
                if let Ok(src) = pool.get(*archive_id) {
                    let head = {
                        let mut g = src.lock().unwrap_or_else(|p| p.into_inner());
                        g.read_head(path, 4096).unwrap_or_default()
                    };
                    let s = String::from_utf8_lossy(&head);
                    if s.contains("semanticSegments")
                        || s.contains("rawSignals")
                        || s.contains("timelinePath")
                        || s.contains("\"startTime\"")
                    {
                        phone_files.push((*archive_id, path.clone()));
                    }
                }
            }
            _ => {}
        }
        if path.contains("Semantic Location History") && l.ends_with(".json") {
            semantic_files.push((*archive_id, path.clone()));
            if let Some(year) = l.split('_').next() {
                if year.len() == 4 && !semantic_years.contains(&year.to_string()) {
                    semantic_years.push(year.to_string());
                }
            }
        }
    }
    semantic_years.sort();
    let total_units =
        (records_files.len() + semantic_files.len() + phone_files.len()) as u64;

    let stats = {
        let tx = conn.transaction()?;
        let mut sink = LocSink::new(&tx, rep, &svc.display_name);
        let mut done = 0u64;

        for (archive_id, path, size) in &records_files {
            rep.send(
                "location",
                &svc.display_name,
                done,
                total_units,
                &format!("Raw records ({:.0} MB)…", *size as f64 / 1_048_576.0),
            );
            let src = pool.get(*archive_id)?;
            let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .with_stream(path, |r| stream_records(r, &mut sink))
                .with_context(|| format!("streaming {path}"))?;
            done += 1;
        }
        for (archive_id, path) in &semantic_files {
            let bytes = read_file(pool, *archive_id, path)
                .with_context(|| format!("reading {path}"))?;
            parse_semantic(&bytes, &mut sink)
                .with_context(|| format!("parsing {path}"))?;
            done += 1;
            if done % 4 == 0 {
                rep.send(
                    "location",
                    &svc.display_name,
                    done,
                    total_units,
                    &format!("Timeline months… {done}/{total_units}"),
                );
            }
        }
        for (archive_id, path) in &phone_files {
            rep.send("location", &svc.display_name, done, total_units, "Phone Timeline export…");
            let bytes = read_file(pool, *archive_id, path)
                .with_context(|| format!("reading {path}"))?;
            parse_phone(&bytes, &mut sink)
                .with_context(|| format!("parsing {path}"))?;
            done += 1;
        }

        sink.finish()?;
        let stats = sink.stats();
        drop(sink);
        tx.commit()?;
        stats
    };

    // Per-day rollup for the timeline browser (local-time days — that's how
    // people remember them).
    rebuild_days(conn)?;

    let item_count = stats.points + stats.visits + stats.trips;
    set_service_stats(conn, svc.service_id, item_count, total_size, stats.dmin, stats.dmax)?;

    // ---- Health notes.
    if stats.points > 0 {
        add_health(
            conn,
            svc.service_id,
            note("good", format!("{} raw GPS points", group_thousands(stats.points))),
        )?;
    }
    if stats.visits > 0 || stats.trips > 0 {
        let years = if semantic_years.is_empty() {
            String::new()
        } else {
            format!(" covering {}", semantic_years.join(", "))
        };
        add_health(
            conn,
            svc.service_id,
            note(
                "good",
                format!(
                    "{} place visits and {} trips{years}",
                    group_thousands(stats.visits),
                    group_thousands(stats.trips)
                ),
            ),
        )?;
    }
    if !phone_files.is_empty() {
        add_health(conn, svc.service_id, note("good", "Phone Timeline export included"))?;
    }
    if item_count == 0 {
        add_health(
            conn,
            svc.service_id,
            note(
                "warn",
                "Location History folder is present but empty — since 2024 Google keeps Timeline data on your phone. Get it via Google Maps → Settings → Personal content → Export Timeline data, then put the file in an extracted Takeout folder next to your zips.",
            ),
        )?;
    } else {
        if phone_files.is_empty() {
            add_health(
                conn,
                svc.service_id,
                note(
                    "info",
                    "Data after ~2024 lives on your phone (Google Maps → Settings → Personal content → Export Timeline data)",
                ),
            )?;
        }
        add_health(conn, svc.service_id, note("info", "Explore it on the Places tab"))?;
    }
    Ok(())
}

fn read_file(pool: &SourcePool, archive_id: i64, path: &str) -> Result<Vec<u8>> {
    let src = pool.get(archive_id)?;
    let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = guard.read_all(path)?;
    Ok(util::strip_bom(&bytes).to_vec())
}

fn group_thousands(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ============================== normalized model ==============================

pub struct LocStats {
    pub points: i64,
    pub visits: i64,
    pub trips: i64,
    pub dmin: Option<i64>,
    pub dmax: Option<i64>,
}

/// Batched writer for all location tables + the heat accumulator.
pub struct LocSink<'a> {
    tx: &'a Transaction<'a>,
    heat: HashMap<(u8, u32, u32), u32>,
    points: i64,
    visits: i64,
    trips: i64,
    dmin: Option<i64>,
    dmax: Option<i64>,
    rep: &'a Reporter,
    label: &'a str,
}

impl<'a> LocSink<'a> {
    pub fn new(tx: &'a Transaction<'a>, rep: &'a Reporter, label: &'a str) -> Self {
        Self {
            tx,
            heat: HashMap::new(),
            points: 0,
            visits: 0,
            trips: 0,
            dmin: None,
            dmax: None,
            rep,
            label,
        }
    }

    fn touch_dates(&mut self, ts: i64) {
        self.dmin = Some(self.dmin.map_or(ts, |m| m.min(ts)));
        self.dmax = Some(self.dmax.map_or(ts, |m| m.max(ts)));
    }

    pub fn push_point(
        &mut self,
        ts: i64,
        lat: f64,
        lon: f64,
        accuracy_m: Option<i64>,
        source: Option<&str>,
        altitude: Option<i64>,
        velocity: Option<i64>,
    ) -> Result<()> {
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return Ok(()); // corrupt row; skip, don't poison the index
        }
        let inserted = self
            .tx
            .prepare_cached(
                "INSERT OR IGNORE INTO loc_points(ts, lat, lon, accuracy_m, source, altitude, velocity)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
            )?
            .execute(params![ts, lat, lon, accuracy_m, source, altitude, velocity])?;
        if inserted > 0 {
            self.points += 1;
            self.touch_dates(ts);
            let (mx, my) = mercator(lat, lon);
            for &z in HEAT_TIERS {
                let side = (1u64 << z) as f64;
                let cx = ((mx * side) as u32).min((1u32 << z) - 1);
                let cy = ((my * side) as u32).min((1u32 << z) - 1);
                *self.heat.entry((z, cx, cy)).or_insert(0) += 1;
            }
            if self.heat.len() >= HEAT_FLUSH_AT {
                self.flush_heat()?;
            }
            if self.points % 100_000 == 0 {
                self.rep.send(
                    "location",
                    self.label,
                    0,
                    0,
                    &format!("{} points indexed…", group_thousands(self.points)),
                );
            }
        }
        Ok(())
    }

    pub fn push_visit(
        &mut self,
        ts_start: i64,
        ts_end: i64,
        lat: f64,
        lon: f64,
        name: Option<&str>,
        address: Option<&str>,
        place_id: Option<&str>,
        confidence: Option<f64>,
        origin: &str,
    ) -> Result<()> {
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return Ok(());
        }
        let inserted = self
            .tx
            .prepare_cached(
                "INSERT OR IGNORE INTO loc_visits(ts_start, ts_end, lat, lon, name, address, place_id, confidence, origin)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            )?
            .execute(params![ts_start, ts_end, lat, lon, name, address, place_id, confidence, origin])?;
        if inserted > 0 {
            self.visits += 1;
            self.touch_dates(ts_start);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_trip(
        &mut self,
        ts_start: i64,
        ts_end: i64,
        activity_raw: Option<&str>,
        distance_m: Option<i64>,
        confidence: Option<f64>,
        path: &[(f64, f64)],
        origin: &str,
    ) -> Result<()> {
        let Some(&(start_lat, start_lon)) = path.first() else {
            return Ok(()); // a trip with no geometry helps nobody
        };
        let &(end_lat, end_lon) = path.last().unwrap();
        let activity = normalize_activity(activity_raw.unwrap_or(""));
        let capped: Vec<[f64; 2]> = if path.len() > MAX_TRIP_PATH {
            let stride = path.len() as f64 / MAX_TRIP_PATH as f64;
            (0..MAX_TRIP_PATH)
                .map(|i| {
                    let p = path[((i as f64 * stride) as usize).min(path.len() - 1)];
                    [p.0, p.1]
                })
                .collect()
        } else {
            path.iter().map(|p| [p.0, p.1]).collect()
        };
        let inserted = self
            .tx
            .prepare_cached(
                "INSERT OR IGNORE INTO loc_trips(ts_start, ts_end, activity, activity_raw, distance_m, confidence,
                                                 start_lat, start_lon, end_lat, end_lon, path_json, origin)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            )?
            .execute(params![
                ts_start,
                ts_end,
                activity,
                activity_raw,
                distance_m,
                confidence,
                start_lat,
                start_lon,
                end_lat,
                end_lon,
                serde_json::to_string(&capped)?,
                origin
            ],
        )?;
        if inserted > 0 {
            self.trips += 1;
            self.touch_dates(ts_start);
        }
        Ok(())
    }

    fn flush_heat(&mut self) -> Result<()> {
        let mut stmt = self.tx.prepare_cached(
            "INSERT INTO loc_heat(z, cx, cy, cnt, lat, lon) VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(z, cx, cy) DO UPDATE SET cnt = cnt + excluded.cnt",
        )?;
        for (&(z, cx, cy), &cnt) in self.heat.iter() {
            let side = (1u64 << z) as f64;
            let (lat, lon) = inv_mercator((cx as f64 + 0.5) / side, (cy as f64 + 0.5) / side);
            stmt.execute(params![z, cx, cy, cnt, lat, lon])?;
        }
        self.heat.clear();
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        self.flush_heat()
    }

    pub fn stats(&self) -> LocStats {
        LocStats {
            points: self.points,
            visits: self.visits,
            trips: self.trips,
            dmin: self.dmin,
            dmax: self.dmax,
        }
    }
}

/// Web-mercator projection to [0,1)².
fn mercator(lat: f64, lon: f64) -> (f64, f64) {
    let x = (lon + 180.0) / 360.0;
    let lat = lat.clamp(-85.05112878, 85.05112878);
    let s = lat.to_radians().sin();
    let y = 0.5 - ((1.0 + s) / (1.0 - s)).ln() / (4.0 * std::f64::consts::PI);
    (x.clamp(0.0, 1.0 - f64::EPSILON), y.clamp(0.0, 1.0 - f64::EPSILON))
}

fn inv_mercator(mx: f64, my: f64) -> (f64, f64) {
    let lon = mx * 360.0 - 180.0;
    let n = std::f64::consts::PI * (1.0 - 2.0 * my);
    let lat = n.sinh().atan().to_degrees();
    (lat, lon)
}

/// One vocabulary across all three schemas (FORMATS.md §3 vocabulary table).
pub fn normalize_activity(raw: &str) -> &'static str {
    match raw.to_ascii_uppercase().as_str() {
        "IN_PASSENGER_VEHICLE" | "IN_VEHICLE" | "IN_CAR" | "IN_ROAD_VEHICLE"
        | "IN_FOUR_WHEELER_VEHICLE" | "DRIVE" | "DRIVING" => "drive",
        "WALKING" | "ON_FOOT" | "WALK" => "walk",
        "RUNNING" | "RUN" => "run",
        "CYCLING" | "ON_BICYCLE" | "CYCLE" | "BIKING" => "cycle",
        "IN_BUS" | "BUS" => "bus",
        "IN_TRAIN" | "IN_RAIL_VEHICLE" | "TRAIN" => "train",
        "IN_SUBWAY" | "SUBWAY" | "IN_TRAM" | "TRAM" | "LIGHT_RAIL" => "transit",
        "FLYING" | "IN_PLANE" | "FLIGHT" => "flight",
        "MOTORCYCLING" | "IN_TWO_WHEELER_VEHICLE" | "MOTORCYCLE" => "motorcycle",
        "SAILING" | "IN_FERRY" | "BOATING" | "BOAT" => "boat",
        "SKIING" | "SNOWBOARDING" => "ski",
        "STILL" => "still",
        "" | "UNKNOWN" | "UNKNOWN_ACTIVITY_TYPE" => "unknown",
        _ => "other",
    }
}

// ============================== Records.json (streaming) ==============================

/// E7 int → degrees, healing the unsigned-wrap bug in old exports
/// (values like 4294967295-ish appear where small negatives were meant).
fn e7(v: i64, wrap_above: i64) -> f64 {
    let v = if v > wrap_above { v - 4_294_967_296 } else { v };
    v as f64 / 1e7
}

#[derive(Deserialize)]
struct RawRecord {
    #[serde(rename = "latitudeE7")]
    lat_e7: Option<i64>,
    #[serde(rename = "longitudeE7")]
    lon_e7: Option<i64>,
    accuracy: Option<i64>,
    altitude: Option<i64>,
    velocity: Option<i64>,
    source: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "timestampMs")]
    timestamp_ms: Option<Value>,
}

impl RawRecord {
    fn ts(&self) -> Option<i64> {
        if let Some(s) = &self.timestamp {
            return util::parse_iso(s);
        }
        match &self.timestamp_ms {
            Some(Value::String(s)) => s.parse::<i64>().ok().map(|ms| ms / 1000),
            Some(Value::Number(n)) => n.as_i64().map(|ms| ms / 1000),
            _ => None,
        }
    }
}

/// Stream `{"locations":[…]}` through the sink without materializing the file.
pub fn stream_records(reader: &mut dyn std::io::Read, sink: &mut LocSink) -> Result<()> {
    let mut de = serde_json::Deserializer::from_reader(std::io::BufReader::new(reader));
    RecordsTop { sink }
        .deserialize(&mut de)
        .map_err(|e| anyhow::anyhow!("Records.json: {e}"))
}

struct RecordsTop<'s, 'a> {
    sink: &'s mut LocSink<'a>,
}

impl<'de> DeserializeSeed<'de> for RecordsTop<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        struct V<'s, 'a>(&'s mut LocSink<'a>);
        impl<'de> Visitor<'de> for V<'_, '_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("Records.json object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
                let mut seen = false;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "locations" {
                        map.next_value_seed(LocationsSeq(self.0))?;
                        seen = true;
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                if !seen {
                    return Err(de::Error::custom("no \"locations\" array"));
                }
                Ok(())
            }
        }
        d.deserialize_map(V(self.sink))
    }
}

struct LocationsSeq<'s, 'a>(&'s mut LocSink<'a>);

impl<'de> DeserializeSeed<'de> for LocationsSeq<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        struct V<'s, 'a>(&'s mut LocSink<'a>);
        impl<'de> Visitor<'de> for V<'_, '_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("locations array")
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
                while let Some(r) = seq.next_element::<RawRecord>()? {
                    let (Some(la), Some(lo), Some(ts)) = (r.lat_e7, r.lon_e7, r.ts()) else {
                        continue;
                    };
                    self.0
                        .push_point(
                            ts,
                            e7(la, 900_000_000),
                            e7(lo, 1_800_000_000),
                            r.accuracy,
                            r.source.as_deref(),
                            r.altitude,
                            r.velocity,
                        )
                        .map_err(de::Error::custom)?;
                }
                Ok(())
            }
        }
        d.deserialize_seq(V(self.0))
    }
}

// ============================== Semantic Location History ==============================

#[derive(Deserialize, Default)]
struct SemanticFile {
    #[serde(default, rename = "timelineObjects")]
    timeline_objects: Vec<TimelineObject>,
}

#[derive(Deserialize, Default)]
struct TimelineObject {
    #[serde(rename = "activitySegment")]
    activity_segment: Option<ActivitySegment>,
    #[serde(rename = "placeVisit")]
    place_visit: Option<PlaceVisit>,
}

#[derive(Deserialize)]
struct LatLngE7 {
    #[serde(rename = "latitudeE7")]
    lat_e7: Option<i64>,
    #[serde(rename = "longitudeE7")]
    lon_e7: Option<i64>,
}

#[derive(Deserialize)]
struct WayPt {
    #[serde(rename = "latE7")]
    lat_e7: Option<i64>,
    #[serde(rename = "lngE7")]
    lng_e7: Option<i64>,
}

#[derive(Deserialize)]
struct SegDuration {
    // Newer files: ISO strings. Oldest files: unix-ms strings.
    #[serde(rename = "startTimestamp")]
    start_timestamp: Option<String>,
    #[serde(rename = "endTimestamp")]
    end_timestamp: Option<String>,
    #[serde(rename = "startTimestampMs")]
    start_timestamp_ms: Option<Value>,
    #[serde(rename = "endTimestampMs")]
    end_timestamp_ms: Option<Value>,
}

impl SegDuration {
    fn range(&self) -> Option<(i64, i64)> {
        let start = self
            .start_timestamp
            .as_deref()
            .and_then(util::parse_iso)
            .or_else(|| ms_value(&self.start_timestamp_ms))?;
        let end = self
            .end_timestamp
            .as_deref()
            .and_then(util::parse_iso)
            .or_else(|| ms_value(&self.end_timestamp_ms))?;
        Some((start, end))
    }
}

fn ms_value(v: &Option<Value>) -> Option<i64> {
    match v {
        Some(Value::String(s)) => s.parse::<i64>().ok().map(|ms| ms / 1000),
        Some(Value::Number(n)) => n.as_i64().map(|ms| ms / 1000),
        _ => None,
    }
}

/// Only the winning probability is consumed; activityType is already on the
/// segment itself.
#[derive(Deserialize)]
struct ActivityProb {
    probability: Option<f64>,
}

#[derive(Deserialize)]
struct WaypointPath {
    #[serde(default)]
    waypoints: Vec<WayPt>,
}

#[derive(Deserialize)]
struct RawPathPoint {
    #[serde(rename = "latE7")]
    lat_e7: Option<i64>,
    #[serde(rename = "lngE7")]
    lng_e7: Option<i64>,
}

#[derive(Deserialize)]
struct SimplifiedRawPath {
    #[serde(default)]
    points: Vec<RawPathPoint>,
}

#[derive(Deserialize)]
struct ActivitySegment {
    #[serde(rename = "startLocation")]
    start_location: Option<LatLngE7>,
    #[serde(rename = "endLocation")]
    end_location: Option<LatLngE7>,
    duration: Option<SegDuration>,
    distance: Option<i64>,
    #[serde(rename = "activityType")]
    activity_type: Option<String>,
    #[serde(default)]
    activities: Vec<ActivityProb>,
    #[serde(rename = "waypointPath")]
    waypoint_path: Option<WaypointPath>,
    #[serde(rename = "simplifiedRawPath")]
    simplified_raw_path: Option<SimplifiedRawPath>,
}

#[derive(Deserialize)]
struct VisitLocation {
    #[serde(rename = "latitudeE7")]
    lat_e7: Option<i64>,
    #[serde(rename = "longitudeE7")]
    lon_e7: Option<i64>,
    #[serde(rename = "placeId")]
    place_id: Option<String>,
    address: Option<String>,
    name: Option<String>,
    #[serde(rename = "locationConfidence")]
    location_confidence: Option<f64>,
}

#[derive(Deserialize)]
struct PlaceVisit {
    location: Option<VisitLocation>,
    duration: Option<SegDuration>,
    #[serde(rename = "visitConfidence")]
    visit_confidence: Option<f64>,
}

fn e7_pair(la: Option<i64>, lo: Option<i64>) -> Option<(f64, f64)> {
    Some((e7(la?, 900_000_000), e7(lo?, 1_800_000_000)))
}

pub fn parse_semantic(bytes: &[u8], sink: &mut LocSink) -> Result<()> {
    let file: SemanticFile = serde_json::from_slice(util::strip_bom(bytes))?;
    for obj in file.timeline_objects {
        if let Some(seg) = obj.activity_segment {
            let Some((start, end)) = seg.duration.as_ref().and_then(|d| d.range()) else {
                continue;
            };
            let mut path: Vec<(f64, f64)> = Vec::new();
            if let Some(p) = seg
                .start_location
                .as_ref()
                .and_then(|l| e7_pair(l.lat_e7, l.lon_e7))
            {
                path.push(p);
            }
            if let Some(wp) = &seg.waypoint_path {
                for w in &wp.waypoints {
                    if let Some(p) = e7_pair(w.lat_e7, w.lng_e7) {
                        path.push(p);
                    }
                }
            } else if let Some(raw) = &seg.simplified_raw_path {
                for w in &raw.points {
                    if let Some(p) = e7_pair(w.lat_e7, w.lng_e7) {
                        path.push(p);
                    }
                }
            }
            if let Some(p) = seg
                .end_location
                .as_ref()
                .and_then(|l| e7_pair(l.lat_e7, l.lon_e7))
            {
                path.push(p);
            }
            // Confidence: probability of the winning activity, 0–100 → 0–1.
            let confidence = seg
                .activities
                .first()
                .and_then(|a| a.probability)
                .map(|p| (p / 100.0).clamp(0.0, 1.0));
            sink.push_trip(
                start,
                end,
                seg.activity_type.as_deref(),
                seg.distance,
                confidence,
                &path,
                "semantic",
            )?;
        }
        if let Some(v) = obj.place_visit {
            let Some((start, end)) = v.duration.as_ref().and_then(|d| d.range()) else {
                continue;
            };
            let Some(loc) = &v.location else { continue };
            let Some((lat, lon)) = e7_pair(loc.lat_e7, loc.lon_e7) else {
                continue;
            };
            // Prefer the place-match confidence (0–100); visitConfidence is
            // "was there a visit at all" and runs high.
            let confidence = loc
                .location_confidence
                .or(v.visit_confidence)
                .map(|c| (c / 100.0).clamp(0.0, 1.0));
            sink.push_visit(
                start,
                end,
                lat,
                lon,
                loc.name.as_deref(),
                loc.address.as_deref(),
                loc.place_id.as_deref(),
                confidence,
                "semantic",
            )?;
        }
    }
    Ok(())
}

// ============================== Phone Timeline export ==============================
//
// No account-Takeout ever contains this schema and real samples vary between
// the Android ("Timeline.json", `semanticSegments`, coords like
// "50.0506312°, 14.3439906°") and iOS ("location-history.json", a bare array,
// coords like "geo:50.050631,14.343990") exports — so this parser is
// deliberately Value-based and defensive rather than struct-locked.

/// "geo:50.05,14.34", "50.05°, 14.34°", or "50.05, 14.34" → (lat, lon).
pub fn parse_coord_str(s: &str) -> Option<(f64, f64)> {
    let s = s.trim().strip_prefix("geo:").unwrap_or(s.trim());
    let (a, b) = s.split_once(',')?;
    let clean = |t: &str| {
        t.trim()
            .trim_end_matches('°')
            .trim()
            .parse::<f64>()
            .ok()
    };
    Some((clean(a)?, clean(b)?))
}

/// Coordinate that may be a string, {"latLng": "…"}, or E7 int pair.
fn val_coord(v: &Value) -> Option<(f64, f64)> {
    match v {
        Value::String(s) => parse_coord_str(s),
        Value::Object(o) => {
            if let Some(Value::String(s)) = o.get("latLng") {
                return parse_coord_str(s);
            }
            let la = o.get("latitudeE7").and_then(Value::as_i64);
            let lo = o.get("longitudeE7").and_then(Value::as_i64);
            e7_pair(la, lo)
        }
        _ => None,
    }
}

/// Number that may arrive as a JSON number or a string ("0.9", "1234.5").
fn val_f64(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

fn val_iso(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::String(s)) => util::parse_iso(s),
        _ => None,
    }
}

/// "INFERRED_HOME" → "Home"; "SEARCHED_ADDRESS" → "Searched address".
fn prettify_semantic_type(s: &str) -> String {
    let s = s.strip_prefix("INFERRED_").unwrap_or(s);
    let lower = s.replace('_', " ").to_lowercase();
    let mut c = lower.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => lower,
    }
}

pub fn parse_phone(bytes: &[u8], sink: &mut LocSink) -> Result<()> {
    let root: Value = serde_json::from_slice(util::strip_bom(bytes))?;
    let segments: &Vec<Value> = match &root {
        Value::Array(a) => a,
        Value::Object(o) => match o.get("semanticSegments") {
            Some(Value::Array(a)) => a,
            _ => anyhow::bail!("phone export: no semanticSegments array"),
        },
        _ => anyhow::bail!("phone export: unexpected top-level JSON"),
    };

    for seg in segments {
        let start = val_iso(seg.get("startTime"));
        let end = val_iso(seg.get("endTime"));

        if let Some(Value::Array(pts)) = seg.get("timelinePath") {
            for p in pts {
                let Some(coord) = p.get("point").and_then(val_coord) else {
                    continue;
                };
                // ts: explicit "time", or start + minute offset.
                let ts = val_iso(p.get("time")).or_else(|| {
                    let mins = val_f64(p.get("durationMinutesOffsetFromStartTime"))?;
                    Some(start? + (mins * 60.0) as i64)
                });
                let Some(ts) = ts else { continue };
                sink.push_point(ts, coord.0, coord.1, None, Some("PHONE"), None, None)?;
            }
        }

        if let Some(visit) = seg.get("visit") {
            let top = visit.get("topCandidate");
            let coord = top
                .and_then(|t| t.get("placeLocation"))
                .and_then(val_coord);
            if let (Some(start), Some(end), Some((lat, lon))) = (start, end, coord) {
                let name = top
                    .and_then(|t| t.get("semanticType"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && *s != "UNKNOWN")
                    .map(prettify_semantic_type);
                let place_id = top
                    .and_then(|t| t.get("placeId"))
                    .and_then(Value::as_str);
                let confidence = val_f64(visit.get("probability"))
                    .or_else(|| val_f64(top.and_then(|t| t.get("probability"))))
                    .map(|c| if c > 1.0 { c / 100.0 } else { c });
                sink.push_visit(
                    start, end, lat, lon,
                    name.as_deref(),
                    None,
                    place_id,
                    confidence,
                    "phone",
                )?;
            }
        }

        if let Some(act) = seg.get("activity") {
            let s_coord = act.get("start").and_then(val_coord);
            let e_coord = act.get("end").and_then(val_coord);
            if let (Some(start), Some(end), Some(sc)) = (start, end, s_coord) {
                let mut path = vec![sc];
                if let Some(ec) = e_coord {
                    path.push(ec);
                }
                let top = act.get("topCandidate");
                let raw = top
                    .and_then(|t| t.get("type"))
                    .and_then(Value::as_str);
                let confidence = val_f64(top.and_then(|t| t.get("probability")))
                    .map(|c| if c > 1.0 { c / 100.0 } else { c });
                let distance = val_f64(act.get("distanceMeters")).map(|d| d as i64);
                sink.push_trip(start, end, raw, distance, confidence, &path, "phone")?;
            }
        }
    }
    Ok(())
}

// ============================== per-day rollup ==============================

/// Rebuild loc_days from scratch (idempotent; local-time day boundaries).
pub fn rebuild_days(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DELETE FROM loc_days;
         INSERT INTO loc_days(day, point_count, visit_count, trip_count, distance_m)
         SELECT day, SUM(p), SUM(v), SUM(t), SUM(d) FROM (
             SELECT date(ts, 'unixepoch', 'localtime') AS day, COUNT(*) AS p, 0 AS v, 0 AS t, 0 AS d
               FROM loc_points GROUP BY day
             UNION ALL
             SELECT date(ts_start, 'unixepoch', 'localtime'), 0, COUNT(*), 0, 0
               FROM loc_visits GROUP BY 1
             UNION ALL
             SELECT date(ts_start, 'unixepoch', 'localtime'), 0, 0, COUNT(*), COALESCE(SUM(distance_m), 0)
               FROM loc_trips GROUP BY 1
         ) GROUP BY day;",
    )?;
    Ok(())
}

// ============================== tests ==============================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn with_sink<F: FnOnce(&mut LocSink)>(f: F) -> (Connection, LocStats) {
        let mut conn = Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        let stats = {
            let tx = conn.transaction().unwrap();
            let rep = Reporter::silent();
            let mut sink = LocSink::new(&tx, &rep, "test");
            f(&mut sink);
            sink.finish().unwrap();
            let s = sink.stats();
            drop(sink);
            tx.commit().unwrap();
            s
        };
        (conn, stats)
    }

    #[test]
    fn records_stream_parses_both_timestamp_forms() {
        let json = br#"{
          "otherJunk": {"nested": [1,2,3]},
          "locations": [
            {"latitudeE7": 445227054, "longitudeE7": -1232669360, "accuracy": 25,
             "source": "GPS", "timestamp": "2023-02-28T06:31:51.119Z"},
            {"latitudeE7": 445227000, "longitudeE7": -1232669000,
             "timestampMs": "1387745915183"},
            {"latitudeE7": 445227001, "longitudeE7": -1232669001,
             "timestampMs": 1387745915183},
            {"activity": [{"whatever": true}]}
          ]
        }"#;
        let (conn, stats) = with_sink(|s| {
            stream_records(&mut &json[..], s).unwrap();
        });
        assert_eq!(stats.points, 3);
        let (lat, lon, src): (f64, f64, Option<String>) = conn
            .query_row(
                "SELECT lat, lon, source FROM loc_points ORDER BY id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!((lat - 44.5227054).abs() < 1e-9);
        assert!((lon - -123.2669360).abs() < 1e-9);
        assert_eq!(src.as_deref(), Some("GPS"));
        // timestampMs string form landed as seconds
        let ts: i64 = conn
            .query_row("SELECT ts FROM loc_points ORDER BY id LIMIT 1 OFFSET 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ts, 1387745915);
        // heat got binned for every tier
        let tiers: i64 = conn
            .query_row("SELECT COUNT(DISTINCT z) FROM loc_heat", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tiers, HEAT_TIERS.len() as i64);
    }

    #[test]
    fn records_dedupe_across_overlapping_exports() {
        let json = br#"{"locations":[
            {"latitudeE7": 1, "longitudeE7": 2, "timestamp": "2024-01-01T00:00:00Z"}
        ]}"#;
        let (_conn, stats) = with_sink(|s| {
            stream_records(&mut &json[..], s).unwrap();
            stream_records(&mut &json[..], s).unwrap(); // same export twice
        });
        assert_eq!(stats.points, 1);
    }

    #[test]
    fn e7_wrap_heals_old_unsigned_bug() {
        // 4294967296 - 350000000 = value stored for -35.0°
        assert!((e7(4_294_967_296 - 350_000_000, 900_000_000) - -35.0).abs() < 1e-9);
        assert!((e7(445_227_054, 900_000_000) - 44.5227054).abs() < 1e-9);
    }

    #[test]
    fn semantic_parses_trip_and_visit() {
        let json = br#"{"timelineObjects": [
          {"activitySegment": {
             "startLocation": {"latitudeE7": 421988502, "longitudeE7": -1217260292},
             "endLocation": {"latitudeE7": 422139152, "longitudeE7": -1217482321},
             "duration": {"startTimestamp": "2024-07-01T18:36:02Z", "endTimestamp": "2024-07-01T18:52:54Z"},
             "distance": 4541,
             "activityType": "IN_PASSENGER_VEHICLE",
             "activities": [{"activityType": "IN_PASSENGER_VEHICLE", "probability": 98.2}],
             "waypointPath": {"waypoints": [{"latE7": 421881980, "lngE7": -1217325286}]}
          }},
          {"placeVisit": {
             "location": {"latitudeE7": 422136455, "longitudeE7": -1217501698,
                          "placeId": "ChIJx", "address": "3132 Shasta Way", "name": "Car Wash",
                          "locationConfidence": 91.9},
             "duration": {"startTimestamp": "2024-07-01T18:52:54Z", "endTimestamp": "2024-07-01T19:11:06Z"},
             "visitConfidence": 86
          }}
        ]}"#;
        let (conn, stats) = with_sink(|s| {
            parse_semantic(json, s).unwrap();
        });
        assert_eq!(stats.trips, 1);
        assert_eq!(stats.visits, 1);
        let (act, dist, path_json): (String, i64, String) = conn
            .query_row(
                "SELECT activity, distance_m, path_json FROM loc_trips",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(act, "drive");
        assert_eq!(dist, 4541);
        let path: Vec<[f64; 2]> = serde_json::from_str(&path_json).unwrap();
        assert_eq!(path.len(), 3); // start + waypoint + end
        let (name, conf): (String, f64) = conn
            .query_row("SELECT name, confidence FROM loc_visits", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(name, "Car Wash");
        assert!((conf - 0.919).abs() < 1e-6);
    }

    #[test]
    fn semantic_oldest_ms_timestamps() {
        let json = br#"{"timelineObjects": [
          {"placeVisit": {
             "location": {"latitudeE7": 10000000, "longitudeE7": 20000000},
             "duration": {"startTimestampMs": "1387745915183", "endTimestampMs": "1387749915183"}
          }}
        ]}"#;
        let (conn, stats) = with_sink(|s| {
            parse_semantic(json, s).unwrap();
        });
        assert_eq!(stats.visits, 1);
        let ts: i64 = conn.query_row("SELECT ts_start FROM loc_visits", [], |r| r.get(0)).unwrap();
        assert_eq!(ts, 1387745915);
    }

    #[test]
    fn phone_android_object_form() {
        let json = r#"{"semanticSegments": [
          {"startTime": "2024-05-01T08:00:00.000-07:00", "endTime": "2024-05-01T09:00:00.000-07:00",
           "timelinePath": [
             {"point": "40.2489561°, -111.6506843°", "time": "2024-05-01T08:10:00.000-07:00"}
           ]},
          {"startTime": "2024-05-01T09:00:00.000-07:00", "endTime": "2024-05-01T10:00:00.000-07:00",
           "visit": {"probability": 0.92,
                     "topCandidate": {"placeId": "ChIJp", "semanticType": "INFERRED_HOME",
                                      "probability": "0.87",
                                      "placeLocation": {"latLng": "40.2489561°, -111.6506843°"}}}},
          {"startTime": "2024-05-01T10:00:00.000-07:00", "endTime": "2024-05-01T10:30:00.000-07:00",
           "activity": {"start": {"latLng": "40.24°, -111.65°"},
                        "end": {"latLng": "40.30°, -111.70°"},
                        "distanceMeters": "8250.5",
                        "topCandidate": {"type": "IN_PASSENGER_VEHICLE", "probability": "0.95"}}}
        ]}"#;
        let (conn, stats) = with_sink(|s| {
            parse_phone(json.as_bytes(), s).unwrap();
        });
        assert_eq!((stats.points, stats.visits, stats.trips), (1, 1, 1));
        let name: String = conn.query_row("SELECT name FROM loc_visits", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "Home");
        let (act, dist): (String, i64) = conn
            .query_row("SELECT activity, distance_m FROM loc_trips", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(act, "drive");
        assert_eq!(dist, 8250);
    }

    #[test]
    fn phone_ios_array_form_with_geo_uris() {
        let json = br#"[
          {"startTime": "2024-06-01T08:00:00Z", "endTime": "2024-06-01T08:45:00Z",
           "timelinePath": [
             {"point": "geo:40.248956,-111.650684", "durationMinutesOffsetFromStartTime": "5"}
           ]},
          {"startTime": "2024-06-01T09:00:00Z", "endTime": "2024-06-01T17:00:00Z",
           "visit": {"probability": "0.95",
                     "topCandidate": {"placeId": "ChIJq", "semanticType": "INFERRED_WORK",
                                      "placeLocation": "geo:40.250000,-111.660000"}}}
        ]"#;
        let (conn, stats) = with_sink(|s| {
            parse_phone(json, s).unwrap();
        });
        assert_eq!((stats.points, stats.visits), (1, 1));
        // point ts = start + 5 min
        let ts: i64 = conn.query_row("SELECT ts FROM loc_points", [], |r| r.get(0)).unwrap();
        assert_eq!(ts, util::parse_iso("2024-06-01T08:05:00Z").unwrap());
        let name: String = conn.query_row("SELECT name FROM loc_visits", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "Work");
    }

    #[test]
    fn coord_forms() {
        assert_eq!(parse_coord_str("geo:50.05,14.34"), Some((50.05, 14.34)));
        assert_eq!(parse_coord_str("50.0506312°, 14.3439906°"), Some((50.0506312, 14.3439906)));
        assert_eq!(parse_coord_str(" -33.9°, 151.2° "), Some((-33.9, 151.2)));
        assert_eq!(parse_coord_str("garbage"), None);
    }

    #[test]
    fn activity_vocabulary_normalizes() {
        assert_eq!(normalize_activity("IN_VEHICLE"), "drive");
        assert_eq!(normalize_activity("IN_PASSENGER_VEHICLE"), "drive");
        assert_eq!(normalize_activity("walking"), "walk");
        assert_eq!(normalize_activity("CYCLING"), "cycle");
        assert_eq!(normalize_activity("FLYING"), "flight");
        assert_eq!(normalize_activity(""), "unknown");
        assert_eq!(normalize_activity("HANG_GLIDING"), "other");
    }

    #[test]
    fn mercator_roundtrip() {
        for &(lat, lon) in &[(0.0, 0.0), (44.52, -123.26), (-33.86, 151.21), (67.9, 12.9)] {
            let (mx, my) = mercator(lat, lon);
            let (la2, lo2) = inv_mercator(mx, my);
            assert!((lat - la2).abs() < 1e-6, "lat {lat} → {la2}");
            assert!((lon - lo2).abs() < 1e-6, "lon {lon} → {lo2}");
        }
    }

    #[test]
    fn trip_path_capped_with_endpoints_kept() {
        let path: Vec<(f64, f64)> = (0..2000).map(|i| (i as f64 / 100.0, 0.0)).collect();
        let (conn, _) = with_sink(|s| {
            s.push_trip(0, 100, Some("WALKING"), None, None, &path, "semantic").unwrap();
        });
        let path_json: String = conn.query_row("SELECT path_json FROM loc_trips", [], |r| r.get(0)).unwrap();
        let stored: Vec<[f64; 2]> = serde_json::from_str(&path_json).unwrap();
        assert_eq!(stored.len(), MAX_TRIP_PATH);
        assert_eq!(stored[0], [0.0, 0.0]);
    }

    #[test]
    fn days_rollup() {
        let (conn, _) = with_sink(|s| {
            s.push_point(1719800000, 40.0, -111.0, None, None, None, None).unwrap();
            s.push_visit(1719800000, 1719803600, 40.0, -111.0, Some("X"), None, None, None, "semantic")
                .unwrap();
            s.push_trip(
                1719800000,
                1719801000,
                Some("WALKING"),
                Some(1500),
                None,
                &[(40.0, -111.0), (40.1, -111.1)],
                "semantic",
            )
            .unwrap();
        });
        rebuild_days(&conn).unwrap();
        let (p, v, t, d): (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT point_count, visit_count, trip_count, distance_m FROM loc_days",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!((p, v, t, d), (1, 1, 1, 1500));
    }
}
