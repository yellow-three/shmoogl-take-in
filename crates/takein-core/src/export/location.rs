//! Location export: the raw track as one GPX per year (imports into
//! everything: Dawarich, GPXSee, Garmin, QGIS), the same points as
//! Dawarich-style GeoJSON, and visits/trips as CSV for spreadsheets.

use super::{ExportCtx, Section, UniqueNames};
use crate::util::safe_filename;
use anyhow::Result;
use rusqlite::params;
use std::io::{BufWriter, Write};

fn iso(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

pub fn export(ctx: &ExportCtx) -> Result<Section> {
    let mut section = Section {
        name: "Location".into(),
        ..Default::default()
    };
    let n_points: i64 = ctx
        .conn
        .query_row("SELECT COUNT(*) FROM loc_points", [], |r| r.get(0))?;
    let n_visits: i64 = ctx
        .conn
        .query_row("SELECT COUNT(*) FROM loc_visits", [], |r| r.get(0))?;
    let n_trips: i64 = ctx
        .conn
        .query_row("SELECT COUNT(*) FROM loc_trips", [], |r| r.get(0))?;
    if n_points + n_visits + n_trips == 0 {
        return Ok(section);
    }
    let dir = ctx.dest.join("Location");
    std::fs::create_dir_all(&dir)?;
    let mut names = UniqueNames::default();

    // ---- Raw track: GPX + GeoJSON, one pass over points in time order,
    // switching output files on year change, new GPX trkseg per day.
    if n_points > 0 {
        let mut stmt = ctx.conn.prepare(
            "SELECT ts, lat, lon, altitude, velocity, accuracy_m FROM loc_points ORDER BY ts",
        )?;
        let mut rows = stmt.query([])?;

        struct YearFiles {
            year: String,
            gpx: BufWriter<std::fs::File>,
            geo: BufWriter<std::fs::File>,
            day: String,
            first_geo: bool,
            points: i64,
        }
        let mut cur: Option<YearFiles> = None;
        let mut done: i64 = 0;

        let finish = |yf: &mut YearFiles| -> Result<()> {
            writeln!(yf.gpx, "    </trkseg>\n  </trk>\n</gpx>")?;
            writeln!(yf.geo, "\n]}}")?;
            yf.gpx.flush()?;
            yf.geo.flush()?;
            Ok(())
        };

        while let Some(row) = rows.next()? {
            let ts: i64 = row.get(0)?;
            let lat: f64 = row.get(1)?;
            let lon: f64 = row.get(2)?;
            let alt: Option<i64> = row.get(3)?;
            let vel: Option<i64> = row.get(4)?;
            let acc: Option<i64> = row.get(5)?;
            let stamp = iso(ts);
            let (year, day) = (stamp[0..4].to_string(), stamp[0..10].to_string());

            let rotate = cur.as_ref().map(|c| c.year != year).unwrap_or(true);
            if rotate {
                if let Some(mut old) = cur.take() {
                    finish(&mut old)?;
                }
                let gpx_name = names.claim(&safe_filename(&format!("GPS Track {year}")), ".gpx");
                let geo_name = names.claim(&safe_filename(&format!("points-{year}")), ".geojson");
                let mut gpx = BufWriter::new(std::fs::File::create(dir.join(&gpx_name))?);
                writeln!(
                    gpx,
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1" creator="Shmoogl Take-In" xmlns="http://www.topografix.com/GPX/1/1">
  <metadata><name>Google Location History {year}</name></metadata>
  <trk>
    <name>{year}</name>
    <trkseg>"#
                )?;
                let mut geo = BufWriter::new(std::fs::File::create(dir.join(&geo_name))?);
                write!(geo, "{{\"type\":\"FeatureCollection\",\"features\":[")?;
                cur = Some(YearFiles {
                    year,
                    gpx,
                    geo,
                    day: day.clone(),
                    first_geo: true,
                    points: 0,
                });
                section.written += 2;
            }
            let yf = cur.as_mut().unwrap();
            if yf.day != day {
                writeln!(yf.gpx, "    </trkseg>\n    <trkseg>")?;
                yf.day = day;
            }
            write!(yf.gpx, "      <trkpt lat=\"{lat}\" lon=\"{lon}\">")?;
            if let Some(a) = alt {
                write!(yf.gpx, "<ele>{a}</ele>")?;
            }
            writeln!(yf.gpx, "<time>{stamp}</time></trkpt>")?;

            if !yf.first_geo {
                write!(yf.geo, ",")?;
            }
            yf.first_geo = false;
            // Dawarich-importable GeoJSON: Point features with these property
            // names (altitude/velocity/timestamp) are what its importer reads.
            write!(
                yf.geo,
                "\n{{\"type\":\"Feature\",\"geometry\":{{\"type\":\"Point\",\"coordinates\":[{lon},{lat}]}},\"properties\":{{\"timestamp\":{ts}{}{}{}}}}}",
                alt.map(|a| format!(",\"altitude\":{a}")).unwrap_or_default(),
                vel.map(|v| format!(",\"velocity\":{v}")).unwrap_or_default(),
                acc.map(|a| format!(",\"accuracy\":{a}")).unwrap_or_default(),
            )?;
            yf.points += 1;
            done += 1;
            if done % 100_000 == 0 {
                ctx.rep.send(
                    "export",
                    "Location",
                    done as u64,
                    n_points as u64,
                    &format!("Track: {done}/{n_points} points"),
                );
            }
        }
        if let Some(mut old) = cur.take() {
            finish(&mut old)?;
        }
    }

    // ---- Visits + trips as CSV.
    if n_visits > 0 {
        let name = names.claim("Visits", ".csv");
        let mut w = csv::Writer::from_path(dir.join(&name))?;
        w.write_record(["start", "end", "name", "address", "latitude", "longitude", "confidence"])?;
        let mut stmt = ctx.conn.prepare(
            "SELECT ts_start, ts_end, name, address, lat, lon, confidence FROM loc_visits ORDER BY ts_start",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            w.write_record([
                iso(r.get(0)?),
                iso(r.get(1)?),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                format!("{}", r.get::<_, f64>(4)?),
                format!("{}", r.get::<_, f64>(5)?),
                r.get::<_, Option<f64>>(6)?
                    .map(|c| format!("{c:.2}"))
                    .unwrap_or_default(),
            ])?;
        }
        w.flush()?;
        section.written += 1;
    }
    if n_trips > 0 {
        let name = names.claim("Trips", ".csv");
        let mut w = csv::Writer::from_path(dir.join(&name))?;
        w.write_record(["start", "end", "activity", "distance_m", "start_lat", "start_lon", "end_lat", "end_lon"])?;
        let mut stmt = ctx.conn.prepare(
            "SELECT ts_start, ts_end, activity, distance_m, start_lat, start_lon, end_lat, end_lon
             FROM loc_trips ORDER BY ts_start",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            w.write_record([
                iso(r.get(0)?),
                iso(r.get(1)?),
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?.map(|d| d.to_string()).unwrap_or_default(),
                format!("{}", r.get::<_, f64>(4)?),
                format!("{}", r.get::<_, f64>(5)?),
                format!("{}", r.get::<_, f64>(6)?),
                format!("{}", r.get::<_, f64>(7)?),
            ])?;
        }
        w.flush()?;
        section.written += 1;
    }

    section.notes.push(format!(
        "{n_points} track points, {n_visits} visits, {n_trips} trips — GPX imports into Dawarich/GPXSee/QGIS"
    ));
    let _ = params![]; // keep rusqlite macro import exercised on all cfgs
    Ok(section)
}
