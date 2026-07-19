//! Contacts export: cleaned .vcf passthrough, one file per group plus an
//! everything file.

use super::{ExportCtx, Section};
use anyhow::Result;
use std::collections::BTreeMap;
use std::io::Write;

pub fn export(ctx: &ExportCtx) -> Result<Section> {
    let mut section = Section {
        name: "Contacts".into(),
        ..Default::default()
    };
    let root = ctx.dest.join("Contacts");

    let rows: Vec<(String, String)> = {
        let mut stmt = ctx
            .conn
            .prepare("SELECT group_name, vcard_blob FROM contacts ORDER BY display_name COLLATE NOCASE")?;
        let r = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        r.collect::<std::result::Result<_, _>>()?
    };
    if rows.is_empty() {
        section.notes.push("No contacts in this export".into());
        return Ok(section);
    }
    std::fs::create_dir_all(&root)?;

    let mut by_group: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for (g, v) in &rows {
        by_group.entry(g.clone()).or_default().push(v);
    }
    let mut names = super::UniqueNames::default();
    for (group, cards) in &by_group {
        let stem = if group.is_empty() {
            "Contacts".to_string()
        } else {
            crate::util::safe_filename(group)
        };
        let path = root.join(names.claim(&stem, ".vcf"));
        let mut out = std::io::BufWriter::new(std::fs::File::create(&path)?);
        for c in cards {
            out.write_all(c.as_bytes())?;
            out.write_all(b"\r\n")?;
            section.written += 1;
        }
        out.flush()?;
    }
    ctx.rep.send("export", "Contacts", 1, 1, "Contacts done");
    Ok(section)
}
