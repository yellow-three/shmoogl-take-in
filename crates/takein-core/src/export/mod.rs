//! Export engine: writes cleanly organized copies of the indexed data to a
//! user-chosen destination. Source archives are never modified.

use crate::progress::Reporter;
use crate::source::SourcePool;
use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub mod calendar;
pub mod contacts;
pub mod exiftool;
pub mod histories;
pub mod keep;
pub mod mail;
pub mod photos;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportConfig {
    pub dest: String,
    pub photos: bool,
    #[serde(default = "yes")]
    pub photos_prefer_edited: bool,
    #[serde(default = "yes")]
    pub photos_keep_originals: bool,
    pub mail: bool,
    #[serde(default)]
    pub mail_format: MailFormat,
    pub contacts: bool,
    pub calendar: bool,
    pub keep: bool,
    pub histories: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MailFormat {
    #[default]
    Mbox,
    Eml,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    pub name: String,
    pub written: i64,
    pub skipped: i64,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub dest: String,
    pub started_at: i64,
    pub finished_at: i64,
    pub sections: Vec<Section>,
}

/// Collision-proof output names: Windows paths are case-insensitive and
/// sanitization can make distinct names collide ("Family/Friends" vs
/// "Family_Friends") — colliding writers get " (2)", " (3)", … suffixes.
#[derive(Default)]
pub struct UniqueNames {
    used: std::collections::HashSet<String>,
}

impl UniqueNames {
    /// `stem` (already sanitized) + `ext` (with dot, may be empty) → unique filename.
    pub fn claim(&mut self, stem: &str, ext: &str) -> String {
        let mut name = format!("{stem}{ext}");
        let mut n = 2;
        while !self.used.insert(name.to_lowercase()) {
            name = format!("{stem} ({n}){ext}");
            n += 1;
        }
        name
    }
}

pub struct ExportCtx<'a> {
    pub conn: &'a Connection,
    pub pool: &'a SourcePool,
    pub rep: &'a Reporter,
    pub dest: PathBuf,
    pub exiftool: Option<PathBuf>,
}

pub fn run_export(
    conn: &Connection,
    pool: &SourcePool,
    rep: &Reporter,
    cfg: &ExportConfig,
    exiftool: Option<PathBuf>,
) -> Result<ExportReport> {
    let started = chrono::Utc::now().timestamp();
    let dest = PathBuf::from(&cfg.dest);
    std::fs::create_dir_all(&dest)?;
    preflight_disk_space(conn, cfg, &dest)?;
    let ctx = ExportCtx {
        conn,
        pool,
        rep,
        dest: dest.clone(),
        exiftool,
    };

    let mut sections = Vec::new();
    if cfg.photos {
        sections.push(photos::export(&ctx, cfg)?);
    }
    if cfg.mail {
        sections.push(mail::export(&ctx, cfg.mail_format)?);
    }
    if cfg.contacts {
        sections.push(contacts::export(&ctx)?);
    }
    if cfg.calendar {
        sections.push(calendar::export(&ctx)?);
    }
    if cfg.keep {
        sections.push(keep::export(&ctx)?);
    }
    if cfg.histories {
        sections.push(histories::export(&ctx)?);
    }

    let report = ExportReport {
        dest: cfg.dest.clone(),
        started_at: started,
        finished_at: chrono::Utc::now().timestamp(),
        sections,
    };
    conn.execute(
        "INSERT INTO export_runs(started_at, finished_at, dest, report_json) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            report.started_at,
            report.finished_at,
            report.dest,
            serde_json::to_string(&report)?
        ],
    )?;
    Ok(report)
}

/// Fail before the first byte is written when the destination clearly can't
/// hold the export — far kinder than "os error 112" twenty gigabytes in.
fn preflight_disk_space(conn: &Connection, cfg: &ExportConfig, dest: &PathBuf) -> Result<()> {
    let size_of_kind = |kind: &str| -> i64 {
        conn.query_row(
            "SELECT COALESCE(SUM(total_size), 0) FROM services WHERE kind = ?1",
            [kind],
            |r| r.get(0),
        )
        .unwrap_or(0)
    };
    let mut needed: i64 = 0;
    if cfg.photos {
        let mult = if cfg.photos_keep_originals { 2 } else { 1 };
        needed += size_of_kind("photos") * mult;
    }
    if cfg.mail {
        // Real folders + user labels overlap heavily; ~1.5x the mbox size is a
        // safe upper-ish estimate after tracking-label pruning.
        needed += size_of_kind("mail") * 3 / 2;
    }
    if cfg.keep {
        needed += size_of_kind("keep");
    }
    if cfg.contacts || cfg.calendar || cfg.histories {
        needed += 200 * 1024 * 1024;
    }
    let available = free_space_of(dest);
    if let Some(avail) = available {
        if (avail as i64) < needed {
            anyhow::bail!(
                "Not enough space at {}: the export needs roughly {:.1} GB but only {:.1} GB is free. Pick another drive or export fewer data types.",
                dest.display(),
                needed as f64 / 1e9,
                avail as f64 / 1e9
            );
        }
    }
    Ok(())
}

#[cfg(windows)]
fn free_space_of(path: &PathBuf) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_bytes: u64 = 0;
    // GetDiskFreeSpaceExW(lpDirectoryName, lpFreeBytesAvailableToCaller, ...)
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailable: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        Some(free_bytes)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn free_space_of(_path: &PathBuf) -> Option<u64> {
    None
}

pub fn last_report(conn: &Connection) -> Result<Option<ExportReport>> {
    use rusqlite::OptionalExtension;
    let json: Option<String> = conn
        .query_row(
            "SELECT report_json FROM export_runs WHERE report_json IS NOT NULL ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
}
