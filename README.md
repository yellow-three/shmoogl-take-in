# Shmoogl Take-In

**A Google Takeout viewer first, migrator second.** Point it at your pile of
`takeout-*.zip` files; it shows you everything inside — photos with their real
dates, mail with your Gmail labels intact, notes, calendars, a map of
everywhere you've been, histories — and exports it cleanly organized. No
config, no fiddling, nothing extracted, nothing modified.

<p align="center">
  <a href="https://github.com/AndrewIsraelsen/shmoogl-take-in/releases/latest/download/Shmoogl.Take-In.exe">
    <img src="https://img.shields.io/badge/⬇%20%20Download%20for%20Windows-Shmoogl%20Take--In-c2703e?style=for-the-badge&labelColor=3d3428" alt="Download for Windows" height="46">
  </a>
</p>
<p align="center">
  One file. No installer, nothing else to set up — download, double-click, point
  it at your Takeout folder.<br>
  <sub>Windows will warn about an unknown publisher the first time (the app
  isn't code-signed yet) — click "More info" → "Run anyway".</sub>
</p>

*Works with Google Takeout exports. Not affiliated with Google.*

## What it does

- **Reads archives in place.** Multi-part, multi-hundred-GB exports are
  stream-indexed into a local SQLite database without extraction. Disk space
  never blocks viewing. Reopening the app is instant.
- **The JSON is the truth.** Photo dates, GPS and descriptions live in Takeout's
  JSON sidecars — matched through every known naming quirk (the late-2024
  `.supplemental-metadata` rename, ~46-char truncation, `(1)` duplicate moves,
  cross-part splits, edited copies) with per-item provenance shown in the UI.
- **Labels survive.** Gmail's `X-Gmail-Labels` header — which every other tool
  throws away — becomes a browsable folder tree and per-label `.mbox` exports
  that import into Thunderbird with structure intact.
- **The Places tab** is a built-in map of your Google Timeline — heatmap of
  everywhere you've been, plus a day-by-day browser with recognized places,
  trips colored by how you traveled, and your raw GPS track. All three
  Google location formats (Records.json, Semantic monthly files, and the
  post-2024 phone export) are normalized into one model. Fully offline.
- **The Histories tab** unifies the data with no other home: My Activity
  (HTML and JSON eras), YouTube, Chrome, Google Chat, Voice, Purchases, Tasks.
- **Export repairs your files.** Photos land in `YYYY/MM` folders with dates,
  GPS and descriptions written *into the files* (little_exif + bundled
  exiftool for videos). Keep notes become Obsidian-ready Markdown. Histories
  become tidy CSV + JSON.

## Stack

Tauri 2 (Rust core + WebView2) · React 19 + TypeScript + Tailwind 4 +
TanStack Virtual · rusqlite (WAL) · zip · mail-parser · little_exif · scraper.

```
crates/takein-core   the engine (ingest, detect, parsers, query, thumbs, export)
crates/takein-cli    headless harness (ingest/stats/verify/export against real data)
src-tauri            Tauri shell: commands, events, takein:// media protocol
src/                 the eight-tab frontend
docs/                the planning package (PRD, FORMATS, ARCHITECTURE, …)
```

## Building

Windows: needs Rust (MSVC), Node LTS, and either VS Build Tools **or** the
portable LLVM+xwin toolchain described in `docs/DEV-SETUP.md` (run cargo with
`--config .cargo/windows-portable.toml`). Linux/macOS: see
`docs/DEV-SETUP.md` ("Building on Linux / macOS").

```powershell
npm install
npm run tauri dev      # dev app
npm run tauri build    # NSIS installer + portable exe
cargo run -p takein-cli -- ingest <folder-of-zips> --db index.db   # headless
```

## Status

v0.1 MVP — everything in `docs/PRD.md` §MVP: ingest, dashboard, six viewers,
local organized export. Verified end-to-end against a real 26 GB ZIP64 export
(574 photos 100% sidecar-matched, 3,809 messages, 18k history items) and a
synthetic edge-case fixture. Roadmap: `docs/ROADMAP.md` (v2 = Immich/Nextcloud/
Dawarich push, map viewer).

## License & credits

[MIT](LICENSE). This project ports format knowledge from
[google_takeout_parser](https://github.com/purarue/google_takeout_parser) (MIT),
bundles [ExifTool](https://exiftool.org) by Phil Harvey (Perl Artistic License),
and owes design inspiration to Timelinize, immich-go, GPTH, Dawarich and others
— **see [CREDITS.md](CREDITS.md) for the full acknowledgments.**
