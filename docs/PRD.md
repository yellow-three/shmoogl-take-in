# PRD — Shmoogl Take-In

## Vision

Google Takeout gives people their data back in the least usable form possible: dozens of split zip files, cryptic JSON sidecars, mbox blobs, and localized folder names. Every existing tool solves one slice (photos→Immich, location→Dawarich) and nothing gives a normal person a way to just **see what's in there** and get it out cleanly.

**Shmoogl Take-In is a desktop app that turns a pile of Takeout zips into a browsable, beautiful, organized archive of your digital life — in three clicks.**

Viewer first, migrator second. The MVP is the best Google Takeout *viewer* in existence. Migration to self-hosted and cloud services layers onto the same parsing engine later, when the data model is proven.

## Target user

- Primary: a person de-Googling (or just backing up) who downloaded Takeout and hit the wall of "now what?" Not necessarily technical. Wants click-and-go.
- Secondary: homelab folks who will later use the v2 integrations (Immich, Nextcloud, Dawarich) — but who benefit from the viewer today to triage *before* importing.

## Product principles

1. **Plug and play.** Pick the folder of zips → see your stuff. No config screens in the critical path. Power users already have the raw files; they don't need knobs from us.
2. **Never extract-first.** Multi-hundred-GB exports must be indexable by streaming the zips in place. Disk space should never block viewing.
3. **The JSON is the truth.** Takeout's authoritative metadata (photo dates, GPS, Gmail labels) lives in sidecars and headers most tools throw away. We never throw it away.
4. **Delight over breadth.** Six data types done beautifully beats sixteen done adequately.
5. **Read-only by default.** The viewer never mutates the source archives. Export writes only to a user-chosen destination.

## MVP scope (v0.1, Windows-first)

### 1. Ingest
- User picks a folder containing Takeout archives (`takeout-*.zip`, multi-part) and/or an already-extracted Takeout folder.
- App stream-indexes **all parts as one logical corpus** into a local SQLite index (file inventory, per-service parse results, sidecar↔media pairings). Progress UI with per-archive status.
- Service detection is **structural, not name-based** (folder names are localized per account language — see FORMATS.md).
- Re-openable: index persists; reopening the app is instant.

### 2. Dashboard ("What's in your export")
- Cards per detected service: item counts, size, date range covered, health notes ("14 photos missing metadata sidecars", "Location History empty — post-2024 exports come from your phone, here's how").

### 3. Viewers
| Tab | Contents | Notes |
|---|---|---|
| **Photos** | Virtualized thumbnail grid + timeline scrubber; detail view with sidecar-merged metadata (true date, GPS, description, album memberships); edited/original toggle | Dates come from JSON sidecars with fuzzy suffix matching (FORMATS.md §2). Thumbnails generated lazily into a local cache. |
| **Mail** | Folder tree materialized from `X-Gmail-Labels` (the thing every other tool flattens); message list; single-message reader (HTML + attachments) | Browsable list MVP; full-text search is v1.x. This is our differentiator. |
| **Contacts** | Grouped list with photos, detail cards | vCard parse; groups from folder structure. |
| **Calendar** | Per-calendar event list grouped by month (simple agenda view, not a rendered calendar grid) | iCal parse. |
| **Keep** | Notes grid (color, pinned, labels), attachments inline | JSON preferred, HTML fallback. |
| **Histories** | One unified tab with sub-sections: Search/My Activity, YouTube watch+search history, Chrome history+bookmarks, Purchases, Google Voice calls/texts/voicemails, Tasks | Each is a filterable, date-sorted list. This is the "data with no other home" tab. |

### 4. Export (local organize)
- User picks output location(s); app writes cleanly organized copies:
  - **Photos:** `YYYY/MM/` folder tree (or albums view), with **EXIF written from sidecar JSON** (date, GPS, description) so files are correct in any tool forever. Edited/original policy: prefer edited, keep original in subfolder (user toggle at export time — the one allowed knob).
  - **Mail:** per-label split into `.mbox` files (or `.eml` folders) so labels survive into any client.
  - **Contacts/Calendar:** cleaned passthrough `.vcf`/`.ics`.
  - **Keep:** Markdown files + attachments (Obsidian/Joplin-ready).
  - **Histories:** tidy CSV/JSON per category.
- Export report: what was written, what was skipped and why.

## User stories (MVP acceptance)

1. *As someone with a 9-part 180 GB Takeout,* I pick the folder, wait through one progress bar, and see a dashboard of everything — without extracting anything or filling my disk.
2. *As a photo hoarder,* I scroll 80k photos smoothly, see correct dates on photos whose EXIF is empty, and export a `2019/07/` tree where every file has real EXIF dates and GPS.
3. *As a Gmail user with 200 labels,* I browse my mail by label in-app, and export per-label mbox files that import into Thunderbird with structure intact.
4. *As a Keep user,* I read my notes in-app and export them as Markdown I can drop into Obsidian.
5. *As anyone,* I open the Histories tab and scroll everything Google remembered me doing, filterable by date and type.

## Non-goals for MVP (explicitly v2+)

- Uploads/integrations: Immich, Nextcloud, Dawarich, iCloud/Microsoft/MultCloud-style cloud targets, rclone.
- Maps/Location timeline map viewer (flagship v2 feature; MVP shows only a "here's what location data you have and how to get more" card).
- Drive contents beyond listing files in the inventory.
- Full-text search across mail/everything (v1.x).
- macOS/Linux *polish and signing* (architecture is cross-platform from day one; only Windows gets QA'd for MVP).
- Editing/curating data in-app (read-only viewer + exporter).

## Naming

- Product: **Shmoogl Take-In**
- Repo slug: `shmoogl-take-in` (binary/app id: `takein`)
- Avoid "Google" in product name/branding (trademark). "Works with Google Takeout exports" is fine as descriptive text.

## Success criteria for MVP

- Andrew's own full Takeout export browses smoothly end-to-end on the Windows machine.
- One non-technical test user gets from zips → browsing photos without instructions.
- Photo export passes verification: EXIF dates/GPS spot-checked correct in 20 random files, zero data loss vs. source.
