//! End-to-end ingest of an extracted export without `archive_browser.html`.
//! `takein-cli ingest <dir>` is a thin wrapper over `ingest::run_ingest`, so
//! this covers the CLI path too.

use std::fs;
use std::path::Path;
use takein_core::{db, ingest, Reporter};

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn extracted_export_without_marker_ingests_its_services() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("export");
    write(
        &src.join("Takeout/Posta/All mail.mbox"),
        b"From a@example.com Thu Jan 01 00:00:00 2015\r\n\
          Subject: Hello\r\n\
          X-Gmail-Labels: Inbox\r\n\
          \r\n\
          Body\r\n\r\n",
    );
    write(
        &src.join("Takeout/Kişiler/contacts.vcf"),
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Test Person\r\nEMAIL:test@example.com\r\nEND:VCARD\r\n",
    );

    let db_path = tmp.path().join("index.db");
    let cfg = ingest::IngestConfig {
        db_path: db_path.clone(),
        source_dir: src.clone(),
        cache_dir: tmp.path().join("cache"),
    };
    ingest::run_ingest(&cfg, &Reporter::silent()).unwrap();

    let conn = db::open(&db_path).unwrap();
    let (archive_path, kind): (String, String) = conn
        .query_row("SELECT path, kind FROM archives", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(kind, "dir");
    assert_eq!(Path::new(&archive_path), src.join("Takeout"));

    let mut kinds: Vec<String> = conn
        .prepare("SELECT kind FROM services ORDER BY kind")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    kinds.sort();
    assert!(kinds.contains(&"mail".to_string()), "services: {kinds:?}");
    assert!(
        kinds.contains(&"contacts".to_string()),
        "services: {kinds:?}"
    );

    // Entry paths keep the zip shape, so the indexed file resolves on disk.
    let entry: String = conn
        .query_row(
            "SELECT entry_path FROM files WHERE entry_path LIKE '%.mbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(entry, "Takeout/Posta/All mail.mbox");
    assert!(src.join(&entry).is_file());
}
