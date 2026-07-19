# ARCHITECTURE — Shmoogl Take-In

## Stack decision

**Tauri 2.x** — web-tech frontend + Rust core.

Why (from stack research, see SESSION-CONTEXT.md for the full report):
- Lean and polished: 3–15 MB installers, ~30–40 MB idle RAM, sub-0.5s startup — matches "proper app, not a hacked script."
- Heavy I/O (streaming multi-GB zips, EXIF writes, mbox parsing) runs in compiled Rust off the UI thread.
- Best built-in auto-updater (signed manifest, differential updates).
- Accepted costs: Rust learning curve (mitigated — Claude writes the code), OS-webview quirks on Linux WebKitGTK (deferred; Windows WebView2 is the MVP target). **Pin exact Tauri versions** — minor releases have carried breaking changes.

Runner-up was Wails/Go (the Takeout ecosystem — immich-go, go-mbox, Timelinize — is Go), rejected for Wails v3 alpha risk. Electron rejected for 100+ MB / 200–300 MB RAM footprint.

## System overview

```
┌────────────────────────── Tauri app ──────────────────────────┐
│  Frontend (WebView2 on Windows)                               │
│  React or Svelte + virtualized lists (TanStack Virtual)       │
│  Tabs: Dashboard | Photos | Mail | Contacts | Calendar |      │
│        Keep | Histories | Export                              │
│        ▲ typed Tauri commands / events (progress streams)     │
│  Rust core                                                    │
│  ┌ ingest: archive walker + service detector                  │
│  ├ parsers: photos-sidecar, mbox, vcard, ical, keep, histories│
│  ├ index: SQLite (rusqlite) — the single source of truth      │
│  ├ thumbnailer: lazy, cached (image + kamadak-exif read)      │
│  ├ exporter: organize/write engine (little_exif writes)       │
│  └ sidecars (externalBin): exiftool (fallback EXIF writer)    │
└───────────────────────────────────────────────────────────────┘
   reads (never mutates)              writes only on export
   Takeout zips in place       →      user-chosen output folder
```

## Rust core — key crates

| Concern | Crate | Notes |
|---|---|---|
| Zip streaming | `rc-zip` (or `async_zip`) | Read entries from multi-GB zips **without extraction**; random access for thumbnail/detail reads |
| SQLite | `rusqlite` (bundled) | Single index DB in app data dir |
| EXIF read | `kamadak-exif` | Read-only, pure Rust |
| EXIF write | `little_exif` | Pure Rust JPEG/PNG/HEIF/AVIF/TIFF/WebP write |
| EXIF fallback | **exiftool as Tauri sidecar** (`externalBin`, per-target binary) | For formats little_exif misses (video dates via QuickTime tags, odd RAW) |
| mbox | hand-rolled reader (simple format: `From ` separators + RFC-5322) + `mail-parser` crate for message parse | `mail-parser` is mature; preserve `X-Gmail-Labels` |
| vCard/iCal | `vcard4`/`ical` crates or hand-rolled | Weakest Rust ecosystem spot; formats are simple, hand-rolling acceptable |
| JSON | `serde_json` | Streaming (`Deserializer::from_reader`) for huge history files |
| Thumbnails | `image` + `fast_image_resize` | Cache to disk keyed by content hash |

## Data flow

1. **Ingest** (one pass, resumable): walk every archive in the chosen folder → for each entry record `(archive, path, size, crc, mtime)` into `files`. No content reads yet except cheap signatures.
2. **Detect** services structurally (see FORMATS.md — never by localized folder name): e.g. presence of `*.mbox` → Mail; media + `*.json` sidecar patterns → Photos; `*.vcf` groups → Contacts.
3. **Parse** per service into typed tables (below). Photos sidecar↔media pairing happens **after** the full corpus is indexed (pairs can span zip parts).
4. **View**: frontend queries via paged Tauri commands; virtualized rendering; media bytes stream on demand from the zip (range reads) through a custom `takein://` protocol handler.
5. **Export**: exporter reads from index + source zips, writes organized output, produces a report.

## SQLite schema sketch

```sql
archives(id, path, size, mtime, status)          -- each zip/tgz part
files(id, archive_id, entry_path, size, crc32)   -- full inventory
services(id, kind, locale_folder_name)           -- detected services
media(id, file_id, taken_at, lat, lon, desc, is_edited,
      sidecar_file_id, exif_taken_at, width, height, hash)
albums(id, title, meta_file_id); album_media(album_id, media_id)
mail_messages(id, file_id, byte_offset, byte_len, msg_id, date,
              from_addr, subject, labels)         -- offsets into mbox, body not copied
mail_labels(id, name); mail_message_labels(...)
contacts(id, file_id, group_name, vcard_blob, display_name, ...)
events(id, calendar_name, uid, start, end, summary, ical_blob)
keep_notes(id, file_id, title, body_md, color, pinned, labels_json)
history_items(id, category, ts, title, url, detail_json)
  -- category: search|youtube_watch|youtube_search|chrome|purchase|voice|tasks
export_runs(id, started_at, dest, report_json)
```

Design rules:
- **mbox bodies are never copied into SQLite** — store `(file_id, byte_offset, byte_len)` and read from the archive on demand.
- Everything is derived: deleting the index and re-ingesting must always work (Timelinize's re-import pain is a warning; we keep the index disposable so schema migrations are cheap during development).

## Frontend

- React (or Svelte — builder's choice at Prompt 1) + TypeScript + Tailwind; TanStack Virtual for all long lists/grids.
- Design language: warm, calm, spacious — this app shows people their memories; it should feel like a gallery, not a database admin tool. No config-soup.
- All heavy queries paged; UI never receives more than a screen's worth of rows.
- Progress via Tauri events (ingest/export emit `{stage, done, total, note}`).

## Licensing strategy (important)

- Our code: MIT or Apache-2.0 (decide at repo creation).
- **Never link/embed AGPL code** (immich-go, Dawarich, Timelinize are all AGPL). v2 integrations shell out to **immich-go as a separate user-installed or sidecar binary** — process boundary keeps licensing clean. `google_takeout_parser` (MIT) may be **ported** (logic/format knowledge) freely with attribution.

## Packaging & updates (MVP = Windows)

- Tauri bundler → NSIS installer + portable exe; app id `com.shmoogl.takein`.
- Auto-update: Tauri updater against a static manifest (GitHub Releases works).
- Code signing: defer for first personal builds; before public release use **Azure Trusted Signing** (~$10/mo, open to individuals) to kill SmartScreen warnings. macOS later: Apple Developer $99/yr + notarization.

## Performance targets

- Ingest ≥ 150 MB/s scan on NVMe (CRC-only pass); 100 GB export indexes in well under 20 min.
- Photo grid: 60 fps scroll over 100k items (virtualized, thumbs lazy).
- Mail: open a 15 GB mbox folder tree instantly after ingest (offset-indexed).
- Memory ceiling during ingest: < 500 MB regardless of export size (streaming, bounded channels).
