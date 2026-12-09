# CLAUDE.md — continuation guide for Shmoogl Take-In

This file is the handoff from the original build session (July 2026, built and
verified end-to-end against a real 26 GB export). Read it fully before
changing code. When you deviate from the docs, update the docs — they are the
spec (`docs/README.md` explains the reading order; `docs/DEV-SETUP.md` records
deviations already made and why).

## What this is

A Windows-first Tauri 2 desktop app that reads Google Takeout zip exports
**in place** (never extracts), indexes them into a disposable SQLite database,
shows six polished viewers (Photos, Mail, Contacts, Calendar, Keep,
Histories), and exports everything cleanly organized. Viewer first, migrator
(v2) second. See `docs/PRD.md` for scope, `docs/ROADMAP.md` for what comes next.

## Invariants — do not break these

1. **Source archives are read-only.** Nothing ever writes to or into the
   user's zips/folders. Exports write only to the user-chosen destination.
2. **The index is disposable.** Deleting `index.db` and re-ingesting must
   always work. Never make anything else the source of truth.
3. **Mail bodies never enter SQLite.** Messages are `(source, byte_offset,
   byte_len)`; bytes come from the spool or a stored zip entry on demand.
4. **The sidecar JSON is the truth for photos** — never trust file EXIF over
   a matched sidecar; record provenance (`taken_src`) for every date.
5. **Service detection is structural, never by folder name** — Takeout folder
   names are localized per account language (`docs/FORMATS.md` §1).
6. **Gmail labels are the differentiator.** `X-Gmail-Labels` must survive
   every code path (view, export).
7. **Less is more.** Cut scope before cutting polish. No config soup — the
   edited/original export toggle is the one allowed knob.

## Building on this machine (Andrew's home PC — no admin, no VS Build Tools)

```powershell
$env:PATH = "C:\dev\toolchain\clang+llvm-22.1.8-x86_64-pc-windows-msvc\bin;" + $env:PATH
cargo --config .cargo/windows-portable.toml build --release -p takein-cli
npm run tauri dev                      # dev app (see note below)
npm run tauri build                    # NSIS installer -> target\release\bundle\nsis\
npx tsc --noEmit                       # frontend typecheck
cargo test -p takein-core              # unit tests (keep them green)
```

The PATH prepend is REQUIRED (lld-link/clang-cl/llvm-rc live there; wiring is
in `.cargo/windows-portable.toml`, passed via `--config`). For the npm
commands, copy that file to the (git-ignored) `.cargo/config.toml` locally
first so cargo auto-loads it — it cannot live there in the repo because its
`[env]` block would break every non-Windows build. Full toolchain story:
`docs/DEV-SETUP.md`. On a normal machine with VS Build Tools, none of this is
needed.

## Building on Linux / macOS

```bash
sudo apt install libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev \
  patchelf build-essential
npm ci
npm run tauri build                    # deb + AppImage (Linux), dmg + app (macOS)
cargo build --release -p takein-cli
```

No cargo config is needed; platform bundle settings live in
`src-tauri/tauri.linux.conf.json` / `tauri.macos.conf.json`. Exiftool is taken
from `PATH` when not bundled (`apt install libimage-exiftool-perl`) — export
degrades gracefully without it. CI mirrors this: `.github/workflows/ci.yml`.

## Testing — never claim a parser works without running these

Real data (a copy, safe to use): `W:\Google Takeout Fable\takeout-20250115T222326Z-001.zip`.
Synthetic edge-case fixture: `W:\takein-fixture` (regenerate with
`powershell -File W:\takein-fixture-stage\build-fixture.ps1`).

```powershell
# Full ingest + summary (real data; ~5 min, mbox spool goes to the cache dir)
takein-cli ingest "W:\Google Takeout Fable" --db W:\t.db --cache W:\takein-cache
# Fixture (seconds; covers cross-part sidecars, truncated names, (1)-quirk,
# edited pairs, EXIF fallback, missing-part warning, contacts/YouTube/voice/purchases)
takein-cli ingest "W:\takein-fixture" --db W:\f.db --cache W:\f-cache
takein-cli stats --db ... ; takein-cli photos-verify --db ... ; takein-cli mail-verify --db ...
takein-cli export <dest> --db ... --exiftool src-tauri\binaries\exiftool.exe
```

Expected real-data baselines (deviations = regression): 4,428 files, **574
media (100% sidecar-matched)**, 3,809 mail messages / 16 labels, 30 events,
580 keep notes, 18,051 history items; location (`location-verify`): **299,928
points, 4,795 visits, 4,774 trips**, range 2023-02-28..2025-01-15, 682
loc_days, heat tiers 13/60/481/3,744/18,223 cells, drive=4,139 trips. Fixture: 9 media = 7 sidecar (1
cross-part, 1 truncated-name) + 2 EXIF. After photo-export changes, verify
EXIF on random exported files with exiftool (`-DateTimeOriginal -s3`) against
`photos-verify` output — the build session held this at 20/20 exact.

Export disk usage is large (mail split ≈ 22 GB from this corpus): export to
W:, never C: (C: has ~25 GB free; the 18.4 GB mail spool lives at
`W:\takein-cache`). GUI testing: screenshot via PowerShell `PrintWindow`
(works even when covered); find the window by **process name takein-app**,
never by title.

## Architecture map (where to change what)

- `crates/takein-core/src/source.rs` — zip/dir access. Entry lookups go
  through a normalized name index (some zips use backslashes). `read_all`
  caps pre-allocation (hostile sizes). Symlinks are skipped.
- `ingest.rs` — orchestration; parser failures downgrade to health warnings,
  never abort. Rescan wipes tables in place if Windows holds the db file.
- `detect.rs` — structural detection with content sniffs. New service? Add a
  signature here + a parser + a `run_parser` call in ingest.rs.
- `parsers/photos.rs` — THE crown jewel. Matching passes A–G are documented
  in the header comment; every pass exists because of a real Takeout quirk.
  Edited-suffix matching is an explicit localized allowlist — a generic
  `-word` rule steals unrelated photos' metadata (audit finding).
- `parsers/mail.rs` — streaming mbox scanner. Spool keys MUST include
  archive_id (two exports can hold the same entry path). Stored entries are
  range-read from the zip directly, deflated ones spool once.
- `parsers/calendar.rs` — RRULE expansion is materialized at parse time
  (cap 400/series). UNTIL gets +24h slack (clock-base mismatch); MONTHLY
  supports nth-weekday and negative BYMONTHDAY; unsupported combos emit
  dtstart only — wrong dates are worse than fewer instances.
- `query.rs` — all read APIs, paged; UI never gets more than a screenful.
- `export/` — every writer uses `UniqueNames` (Windows case-insensitive
  collisions). Photos: two-pass so a failed preferred twin promotes the
  survivor; little_exif parse failures must route to exiftool (never write
  from an empty Metadata — it wipes orientation/camera data). Mail export
  skips tracking labels (Unread/Opened/Important/Category *) by design.
- `src-tauri/src/lib.rs` — commands + `takein://` protocol
  (thumb/media/file/mail-att/contact-photo). Protocol work runs on a bounded
  worker pool with `catch_unwind`; all Source locks are poison-tolerant
  (`unwrap_or_else(|p| p.into_inner())`) — keep new locks the same. Video
  spooling streams to temp + atomic rename + size validation.
- `src/` frontend — TanStack Virtual everywhere; pages loaded by index maps
  (`Map<number, Row>`); the mail reader iframe keeps `sandbox=""` AND the
  injected CSP meta (both, always — "nothing leaves your machine" promise).

## Hard-won gotchas (each cost real debugging time)

- Real Takeout zips are **ZIP64**; .NET Framework tools misread them — trust
  the Rust `zip` crate, and bsdtar (`tar -xf`) for manual sampling.
- Parse defensively: BOM-strip every text file (`util::strip_bom`), accept
  both `2024:04:28` and `2024-04-28` EXIF datetime forms (kamadak's
  display_value uses dashes), treat 1980 zip mtimes as "no date".
- My Activity / YouTube History HTML is fully localized: dates
  (`11 Ara 2022 18:00:10 GMT+03:00`, `11. Dezember 2022, 18:00:10 MEZ`) and
  titles that put the link before the verb (`<a>Video</a> izlendi`) — handled
  by `util::parse_activity_html_date` and line-joining in
  `parsers/histories.rs`; never key off English leaf names (see `docs/FORMATS.md` §9/§11).
- Chat dates are "Monday, December 19, 2022 at 10:46:31 PM UTC".
- Never bulk-edit source files with PowerShell regex (`Get-Content`/`-replace`
  mojibakes UTF-8). Use proper editor tooling or byte-safe .NET IO.
- `blake3` is pinned to `features=["pure"]` (no MASM on this box); keep it.
- Background shells here buffer piped output — long jobs should `Out-File`
  their report so a timeout can't eat it; task timeout max is 10 min, so
  chain ingest and export as separate runs.

## Quality bar for future work

Match the existing standard: after ANY parser/export change run the fixture
ingest + real ingest + relevant verify command and compare against the
baselines above; keep `cargo test` and `tsc --noEmit` green; verify claims
against real data, not compilation. Prompts 0–10 in `docs/BUILD-PROMPTS.md`
all passed acceptance — do not regress them. When docs and reality disagree,
trust the export in hand and fix the doc (`docs/FORMATS.md` is the parser
bible). For UI work, keep the warm/calm design language — this app shows
people their memories; it's a gallery, not an admin tool.

## v2 (July 2026): the Places map + polish

v0.2.0 added: full Location History parsing (all three schemas → loc_points/
loc_visits/loc_trips/loc_heat/loc_days; `parsers/location.rs` streams the
multi-hundred-MB Records.json with a serde DeserializeSeed and bins a
multi-resolution mercator heat grid while streaming), query::loc_* APIs, the
Places tab (MapLibre + bundled world-atlas basemap — no tiles, fully offline),
Google-Photos-style month headers in the photos grid, row-major Keep masonry
(date order reads left→right), and a portable single-exe release asset.
`takein-cli location-verify` is the acceptance harness. Real-data location
baselines: see the Testing section.

## Next work (pick up here)

**docs/V3-PLAN.md is the authoritative deferred-work list** (location export
is already written but unwired; service pushes; detailed offline basemap;
phone-export fixture). Older polish items still open:
1. Save-all-attachments + attachment thumbnails in the mail reader
   (`mail-att` protocol route already serves bytes).
2. Video thumbnails (currently placeholder tiles; needs a frame extractor —
   consider ffmpeg sidecar, weigh the size cost).
3. Album membership when Takeout duplicates media into album folders is
   implemented but untested against an export that does it (this one doesn't).
4. Full-text search (SQLite FTS5 over mail subjects/bodies first) — v1.0 item.
5. `.tgz` support and extracted-folder QA — v0.2 items (`docs/ROADMAP.md`).
6. A zran-style deflate checkpoint index could eliminate the 18 GB mail
   spool (v1.x; see `docs/DEV-SETUP.md` deviation #2).
7. Windows code signing before public promotion (Azure Trusted Signing,
   ~$10/mo — kills the SmartScreen warning).

Release process: bump version in `src-tauri/tauri.conf.json`,
`src-tauri/Cargo.toml`, `package.json`, `src/components/About.tsx`; build;
`gh release create vX.Y.Z "target\release\bundle\nsis\<setup>.exe" --title ... --notes ...`.
Repo: https://github.com/AndrewIsraelsen/shmoogl-take-in (public, MIT —
update CREDITS.md when new code/inspiration enters).
