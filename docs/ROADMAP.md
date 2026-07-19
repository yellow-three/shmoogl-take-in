# ROADMAP — Shmoogl Take-In

Guiding rule: **less is more.** Each phase ships something complete and delightful; nothing enters a phase until the previous one is genuinely done (works on a real full-size export, feels good to use).

## v0.1 — MVP: "The Google Takeout Viewer" (Windows)

Everything in PRD.md §MVP:
- Ingest folder of zips → one indexed corpus (no extraction), progress UI
- Dashboard with per-service health cards
- Viewers: Photos, Mail (label-aware), Contacts, Calendar, Keep, Histories
- Local organized export (photos w/ EXIF repair, per-label mbox, Markdown Keep, vcf/ics, CSV histories)
- Unsigned Windows installer + portable exe; auto-update wiring in place

## v0.2 — Hardening + first outsiders

- Fixes from dogfooding Andrew's full export end-to-end
- Handle `.tgz` exports; extracted-folder (non-zip) input; graceful partial-corpus warnings ("part 3 of 9 missing")
- 2–3 outside testers' exports (different account locales!) parse cleanly
- Basic telemetry-free crash reporting (local log bundle the user can share)

## v1.0 — Public release

- **Windows code signing** via Azure Trusted Signing (~$10/mo, individuals eligible) — kills SmartScreen scare
- Landing page live (see LANDING-PAGE-BRIEF.md) with download
- Full-text search: mail first (the killer), then everything (SQLite FTS5 over the index)
- Polish pass: empty states, first-run experience, keyboard nav

## v1.x — Breadth on the viewer

- macOS build (+ $99/yr Apple Developer, notarization), then Linux (AppImage/deb; QA the WebKitGTK webview)
- More Histories categories: Play Store, Fit summaries, Maps reviews/saved places, Access Log Activity
- Drive: browsable file inventory with type breakdown
- Export presets ("Obsidian pack", "Thunderbird pack", "Archive pack")

## v2 — The Migrator (the original vision, now on proven foundations)

- **Immich push** — shell out to bundled/user-installed immich-go (AGPL-safe process boundary)
- **Nextcloud** — contacts/calendar/files via CardDAV/CalDAV/WebDAV
- **Dawarich push** for location (+ chunking helper for its upload cap)
- **Maps/Timeline viewer** — the flagship: MapLibre GL JS + PMTiles offline basemap, all three location schemas normalized (FORMATS.md §3), heatmap + trips playback
- **Cloud targets** (MultCloud-style): via rclone shell-out — Google Photos↔iCloud/OneDrive etc. without building N integrations
- **Google Data Portability API** investigation: official API (launched 2024) for user-consented programmatic export — could let the app *trigger and fetch* Takeout data itself, removing the manual download dance entirely. (Answers the old "programmatically create/download Takeout" question from the user's research bookmarks.)

## Explicit never-list (unless something big changes)

- No cloud service of our own holding user data (local-first forever; the landing page can say this loudly)
- No editing/curation features (we view and move data faithfully; we don't become a photo manager)
- No Electron rewrite, no plugin SDK before v2 ships

## Cost line items

- Azure Trusted Signing ~$10/mo (v1.0)
- Apple Developer $99/yr (v1.x macOS)
- Domain + static hosting for landing page (~$15/yr)
