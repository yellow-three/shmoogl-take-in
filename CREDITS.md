# Credits & Acknowledgments

Shmoogl Take-In stands on a lot of shoulders. This file credits the code we
ported, the software we bundle, and the projects whose ideas and hard-won
format knowledge shaped this one.

## Ported code & format knowledge

- **[google_takeout_parser](https://github.com/purarue/google_takeout_parser)**
  by purarue (and originally Sean Breckenridge) — MIT License.
  The parsing logic for both the legacy-HTML and new-JSON eras of My Activity
  and YouTube history was ported from this project's battle-tested Python
  implementation. It is the definitive reference for the long tail of Takeout
  formats. Thank you.

## Bundled software

- **[ExifTool](https://exiftool.org/)** by Phil Harvey — Perl Artistic
  License / GPL (same terms as Perl itself). An unmodified Windows build is
  bundled as a sidecar binary (`binaries/exiftool.exe` + `exiftool_files/`)
  to write dates and GPS into videos and formats our pure-Rust path can't.
  ExifTool is a masterpiece of metadata engineering; nothing else comes close.

## Prior art & inspiration

These projects informed the architecture and product decisions (documented in
`docs/PRIOR-ART.md`); no code was taken from them:

- **[Timelinize](https://github.com/timelinize/timelinize)** by Matt Holt
  (AGPL-3.0) — the closest existing thing: zip-in-place ingestion into a
  SQLite index with built-in viewers. An architectural reference for the
  "never extract" design.
- **[immich-go](https://github.com/simulot/immich-go)** by simulot
  (AGPL-3.0) — the definitive Google Photos Takeout importer. Its handling of
  the sidecar-matching minefield (naming eras, truncation, duplicates)
  established what "correct" looks like; a future release plans to shell out
  to it for the Immich upload path.
- **[GooglePhotosTakeoutHelper](https://github.com/TheLastGimbus/GooglePhotosTakeoutHelper)**
  by TheLastGimbus — popularized the "organize Takeout photos into a
  chronological tree" workflow this app's photo export continues (with EXIF
  written into the files).
- **[Dawarich](https://github.com/Freika/dawarich)** by Freika (AGPL-3.0) —
  reference for the three incompatible Location History schemas and the
  planned v2 integration target for location data.
- **[gmail-mboxsplitter](https://github.com/f00b4r0/gmail-mboxsplitter)** —
  proved the per-label mbox split concept our mail export builds on.
- **Samer Albahra's** essay
  [Escaping the Google Photos Ecosystem](https://albahra.com/2024/07/exporting-google-photos-to-self-hosted-storage)
  — the clearest narrative of the exact user journey this app serves.
- **[locationhistoryformat.com](https://locationhistoryformat.com)** — the
  community-maintained Location History format reference.

## Libraries

The Rust engine is built on `zip`, `rusqlite`, `mail-parser`, `little_exif`,
`kamadak-exif`, `image`, `fast_image_resize`, `scraper`, `serde`, `chrono`,
`blake3`, `crossbeam-channel`, `csv`, `regex`, `encoding_rs` and friends; the
app on **Tauri 2**; the UI on **React**, **TypeScript**, **Tailwind CSS** and
**TanStack Virtual**. Licenses are the crates'/packages' own (MIT/Apache-2.0);
see `Cargo.lock` and `package-lock.json` for the full trees.

## Trademarks

"Google", "Google Takeout", "Gmail", "Google Photos" and "Google Keep" are
trademarks of Google LLC. Shmoogl Take-In is an independent project that works
with Google Takeout exports and is not affiliated with or endorsed by Google.
