//! Calendar export: lossless .ics passthrough straight from the archives.

use super::{ExportCtx, Section};
use anyhow::Result;

pub fn export(ctx: &ExportCtx) -> Result<Section> {
    let mut section = Section {
        name: "Calendar".into(),
        ..Default::default()
    };
    let root = ctx.dest.join("Calendar");

    // Copy every .ics file found under calendar service roots, verbatim.
    let files: Vec<(i64, String)> = {
        let mut stmt = ctx.conn.prepare(
            "SELECT f.archive_id, f.entry_path FROM files f
             JOIN services s ON s.kind = 'calendar'
                AND f.entry_path LIKE s.root_path || '/%'
             WHERE f.is_dir = 0 AND LOWER(f.entry_path) LIKE '%.ics'",
        )?;
        let r = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        r.collect::<std::result::Result<_, _>>()?
    };
    if files.is_empty() {
        section.notes.push("No calendars in this export".into());
        return Ok(section);
    }
    std::fs::create_dir_all(&root)?;

    let mut names = super::UniqueNames::default();
    for (archive_id, entry_path) in &files {
        let leaf = entry_path.rsplit('/').next().unwrap_or(entry_path);
        let src = ctx.pool.get(*archive_id)?;
        let bytes = {
            let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
            guard.read_all(entry_path)?
        };
        let safe = crate::util::safe_filename(leaf);
        let (stem, ext) = match safe.rsplit_once('.') {
            Some((s, e)) => (s.to_string(), format!(".{e}")),
            None => (safe, String::new()),
        };
        std::fs::write(root.join(names.claim(&stem, &ext)), bytes)?;
        section.written += 1;
    }
    ctx.rep.send("export", "Calendar", 1, 1, "Calendar done");
    Ok(section)
}
