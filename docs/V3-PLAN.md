# V3 PLAN — parked work (written 2026-07-20, when v2 was rescoped)

v2 (shipping now) = built-in Dawarich-style map viewer + viewer polish
(date sorting, Google-Photos-style month breaks) + dead-simple install
(single portable .exe + big README download button).

Everything below is **v3** — deliberately deferred, some of it already built:

1. **Location export (GPX/GeoJSON/CSV)** — `crates/takein-core/src/export/location.rs`
   already exists, finished but NOT wired into `export/mod.rs` (no `pub mod
   location;`, no ExportConfig flag, no UI toggle, untested against real data).
   Wiring it + preflight estimate + Export-tab checkbox is ~1 hour of work.
2. **Service pushes** (the original Migrator vision): Immich via bundled
   immich-go (AGPL-safe process boundary), Nextcloud CardDAV/CalDAV/WebDAV,
   Dawarich upload (chunking helper). Needs live servers to verify — build
   when the homelab is back up.
3. **Cloud-to-cloud via rclone shell-out**; Google Data Portability API
   investigation (see ROADMAP v2 notes).
4. **Detailed offline basemap**: the v2 map ships with a bundled Natural-Earth
   countries layer (no street detail). v3: optional protomaps `.pmtiles`
   download into app data, served through the `takein://` protocol (it
   already supports HTTP Range), + glyphs bundle for labels.
5. **Phone Timeline export fixture coverage** — parser + unit tests exist for
   both Android/iOS phone-export forms (`parsers/location.rs` tests), but the
   synthetic fixture (`build-fixture.ps1`) was never extended with them, and
   no real phone export has been tested. Get a real one from Google Maps →
   Settings → Personal content → Export Timeline data.
6. Remaining CLAUDE.md next-work items: save-all-attachments, video
   thumbnails, FTS5 search, .tgz support, code signing.

State handoff: location parsing/queries/UI shipped in v2 are the foundation —
loc_points/loc_visits/loc_trips/loc_heat/loc_days tables, query::loc_*,
location_* Tauri commands, `location-verify` CLI. See CLAUDE.md for baselines.
