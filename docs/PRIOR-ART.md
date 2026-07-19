# PRIOR ART — Existing Google Takeout Solutions (researched July 2026)

Reference catalog of everything found, with licenses, status, and build-on vs. rewrite calls. Bottom line: **there is real whitespace** — no existing product parses a whole Takeout and routes each data type to viewer / organized local files / services. The landscape is single-purpose silos.

## The closest thing: Timelinize

- **What:** Matt Holt's (Caddy) successor to `timeliner`. Cross-platform desktop app (Go backend ~72% + local web UI) that ingests personal data from many sources into one local timeline: SQLite index, files organized on disk by date, entity recognition (people/pets/orgs) across sources. **Ingests Takeout zips without extracting.** Built-in timeline and map viewers.
- **Sources:** Google Takeout (Photos, Location History), iCloud, Facebook, Instagram, Twitter/X, Strava, contacts, email, messages, health.
- **Status/license:** Active (v0.0.28 Oct 2025, ~3.6k stars) but **explicitly pre-alpha** — schema changes force full re-imports. **AGPL-3.0** (deliberately anti-proprietary-reuse).
- **Why we're different:** it's a *sink* (everything into its own timeline store), not a viewer/router of the export itself. Use as an **architectural reference** (Go+webview, zip-in-place ingestion, SQLite index) — do not fork (AGPL + pre-alpha).
- https://github.com/timelinize/timelinize · https://timelinize.com

## Photos

- **immich-go** (simulot) — THE Google Photos→Immich importer. Single Go binary; sidecar matching incl. new `.supplemental-metadata.json` naming, albums, GPS/descriptions, burst stacking, RAW+JPEG, dedupe by hash, iCloud takeout too, server-to-server migration. Very active (v0.32.0 June 2026, ~6.5k stars). **AGPL-3.0.** → v2: shell out to it as a separate binary for the Immich path. Never rewrite this.
  https://github.com/simulot/immich-go
- **GooglePhotosTakeoutHelper (GPTH)** (TheLastGimbus) — the popular "organize Takeout photos into chronological local folders" tool (5.5k+ stars, 160k+ downloads), Dart. **Effectively dead:** last release Sept 2023, breaks on new sidecar naming, doesn't write EXIF (filesystem timestamps only), silently drops descriptions. Community fork: **GPTH_Neo** (Xentraxx). → Our local photo organizer fills this gap, properly (EXIF written into files).
  https://github.com/TheLastGimbus/GooglePhotosTakeoutHelper · https://github.com/Xentraxx/GooglePhotosTakeoutHelper_Neo
- Small hobby fixers (reference only): GooglePhotosMatcher (anderbggo), GoogleTakeoutPhotoFixer (JeppeKlitgaard), GooglePhotosExportOrganizer, treymo/google-takeout-helper.
- **PhotoPrism** — the other self-hosted photo destination besides Immich.

## Location / Timeline

- **Dawarich** (Freika) — active self-hosted Google Timeline replacement with web map UI. Imports **all three** Takeout location formats (Records.json, Semantic monthly, phone Timeline export) + OwnTracks/GPX/GeoJSON; integrates with Immich/PhotoPrism geotagged photos. **AGPL.** Known quirk: phone-takeout importer historically capped ~5 MB uploads (chunking helper = value-add). → v2 target + format reference.
  https://github.com/Freika/dawarich · https://dawarich.app
- **OwnTracks** — location format/ecosystem worth emitting for compatibility.
- **GPSBabel** has a `googletakeout` input format; assorted JSON→GPX/KML converters exist.

## Mail

- **No polished tool exists — genuine gap.** Standard path: Thunderbird + **ImportExportTools NG** add-on (large mbox freezes/crashes; Gmail labels flattened; metadata loss).
- **gmail-mboxsplitter** (f00b4r0) — splits mbox by `X-Gmail-Labels` into per-label files; proves the concept we're building into the viewer.
  https://github.com/f00b4r0/gmail-mboxsplitter
- Windows shareware converters (BitRecover, SysTools) — closed, paid, ugly; validates willingness-to-pay.
- Self-hosted archives (Mailpiler etc.) exist but with no Takeout pipeline.

## Contacts / Calendar

- Solved by standards: Takeout emits vCard/iCal which import directly into Nextcloud/Radicale/Baïkal (CardDAV/CalDAV), Outlook, Apple. Python `vobject` for reference parsing. No dedicated tool needed — we just view + clean-passthrough.

## Keep

- Fragmented hobby converters: **google-keep-convert** (francois-ferrandis), **keep-to-joplin** (cookiebinary1), Google-Keep-to-Joplin (keshavsapra), a Joplin importer plugin, **google-keep-extractor** (tpwo, →Markdown). Targets: Joplin/Markdown/Nextcloud Notes/Notesnook/memos. No dominant tool → easy win for us.

## The long tail (Histories)

- **google_takeout_parser** (purarue — maintained fork of seanbreckenridge's) — Python, **MIT license**, active (v0.1.13 June 2025). Parses My Activity, Chrome history, Play installs, Keep, Location (semantic + standard), YouTube history/comments/likes; handles **both legacy-HTML and new-JSON** eras. → The format-knowledge goldmine for our Histories tab; MIT means we can port logic freely (it's Python, so port, don't embed).
  https://github.com/purarue/google_takeout_parser

## Commercial / web viewers (validate the viewer concept)

- **TakeoutReader** (takeoutreader.com) — browser-based private Takeout→readable-reports viewer. Viewer-only, no export/repair.
- **4n6 Google Takeout Viewer**, BitRecover "Takeout to New Account" — Windows forensic/migration shareware.

## Cloud-to-cloud (v2 breadth reference)

- **MultCloud** — commercial cloud-to-cloud mover the user referenced as a model. Open-source adjacent: **rclone** (supports Google Photos, Drive, OneDrive, iCloud Drive, WebDAV/Nextcloud, and ~70 backends) — the natural engine if v2 wants MultCloud-style breadth without building N integrations.

## License strategy summary

| Project | License | Our usage |
|---|---|---|
| Timelinize | AGPL-3.0 | Architectural reference only |
| immich-go | AGPL-3.0 | Shell out as separate binary (v2) |
| Dawarich | AGPL-3.0 | Integration target via its API/imports (v2) |
| google_takeout_parser | MIT | Port format logic with attribution |
| gmail-mboxsplitter | (check repo) | Concept reference |
| rclone | MIT | Shell out (v2) |

Rule: **never link AGPL code into the app**; process boundaries (sidecar binaries) keep our MIT/Apache licensing clean.

## User's own research bookmarks (raindrop: "google take-in")

- google_takeout_parser (covered above)
- Dawarich (covered above)
- "Escaping the Google Photos Ecosystem: A Journey to Self-Hosted Photo Management" — Samer Albahra: https://albahra.com/2024/07/exporting-google-photos-to-self-hosted-storage (good narrative of the exact user journey we serve)
- "How to programmatically create/download Google Takeout archive?" — Web Apps SE: https://webapps.stackexchange.com/questions/123300 (no supported way historically; see ROADMAP — Google's official **Data Portability API** (2024) is the modern answer)
