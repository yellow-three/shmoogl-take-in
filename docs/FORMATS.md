# FORMATS — Google Takeout Format Reference (as of 2025–2026)

The parser bible. Built from July 2026 research. **Overarching rule: Takeout format is not stable over time or across accounts.** The same service emits different formats depending on export date and account language, and a single export can mix old and new conventions. Parse defensively; never assume one convention.

## 1. General Takeout mechanics

- **Archive types:** `.zip` (max **4 GB**/file) or `.tgz` (max **50 GB**/file). Large exports split into numbered parts: `takeout-YYYYMMDDTHHMMSSZ-001.zip`, `-002.zip`, …
- **⚠ Parts are one logical corpus.** Google does NOT keep related files together — a photo and its JSON sidecar can be in *different* parts. Index every archive before doing any pairing.
- **Folder names are LOCALIZED** to the account language ("Google Photos" vs "Google Fotos"; even the root "Takeout" varies). **Never detect services by English folder-name matching.** Detect structurally: file signatures, extensions, known leaf filenames (`MyActivity.json`, `*.mbox`, `archive_browser.html` siblings), path shapes.
- `archive_browser.html` at root describes contents — but is sometimes missing (known bug). Don't depend on it; use it opportunistically for locale hints.
- Download links expire in ~7 days with limited download counts. UX note: tell users to re-export if their archive set is incomplete.

## 2. Google Photos — hardest parser, build first and best

**Shape:** media files (jpg/heic/png/mp4/…) + one JSON sidecar per media item, in `Photos from YYYY/` year folders plus album-name folders (albums also carry an album metadata JSON).

**Sidecar JSON fields (authoritative!):** `photoTakenTime.timestamp` (Unix s), `geoData`/`geoDataExif` (lat/lon/alt), `description`, `favorited`, `people`, `googlePhotosOrigin`. The file's own EXIF is often stripped/absent — **the JSON is the truth**.

**The sidecar-matching minefield (all must be handled):**
1. **Naming changed silently in late 2024:** old `IMG_1234.jpg.json` → new `IMG_1234.jpg.supplemental-metadata.json`. Exports today can contain **either or both**.
2. **~46-char filename truncation** clips the suffix mid-word: `.supplemental-metadata.json`, `.supplemental-metadat.json`, `.supplemental-metad.json`, `.supplemental-me.json`, `.suppl.json`, … all the same thing. **Fuzzy suffix matching required** (match `.suppl*` prefix family, or strip any `.s[a-z-]*\.json` tail).
3. **Extension-in-basename inconsistency:** `IMG_1234.jpg` may pair with `IMG_1234.jpg.json` OR `IMG_1234.json`.
4. **Duplicate-numbered files:** `IMG_1234(1).jpg` pairs with `IMG_1234.jpg(1).json` (the `(1)` moves!).
5. **Edited copies:** `IMG_1234-edited.jpg` (suffix localized too, e.g. `-bearbeitet`) usually shares the original's sidecar. Policy: prefer edited for display/export, keep original.
6. **Motion/Live photos:** still + sibling/embedded video (`.MP`/`.MP4` component) — pair and stack.
7. **Missing sidecars happen** (acknowledged Google bug). Fallback order: sidecar → EXIF → filename-derived date (`IMG_20190704_...`, `PXL_...`) → archive mtime. Track provenance per item so the UI can show confidence.
8. Cross-part pairing (see §1).

**Export writing:** copy media + write EXIF from sidecar (DateTimeOriginal, GPS, ImageDescription) via `little_exif`; **exiftool sidecar binary** for videos (QuickTime `CreateDate`) and exotic formats.

## 3. Location History / Timeline — three incompatible schemas

**The 2024 change:** Google killed account-level web Timeline; data moved on-device. Fresh account Takeout "Location History" is often **empty or legacy-only**. Current data exports from the phone: Google Maps → Settings → Personal content → **Export Timeline data** → `Timeline.json` / `location-history.json`.

| Format | Source | Detect by top-level key | Coordinates | Timestamps |
|---|---|---|---|---|
| Records.json | old account Takeout | `{"locations":[…]}` | `latitudeE7`/`longitudeE7` **int ÷10⁷** | `timestampMs` (Unix ms) in old records, `timestamp` (ISO-8601) in newer — both in one file |
| Semantic Location History | old account Takeout, monthly files `2021_JANUARY.json` | `{"timelineObjects":[…]}` | `latitudeE7`/`longitudeE7` in places but **`latE7`/`lngE7` in waypoints** | ISO-8601 |
| Phone Timeline export | on-device (post-2024) | `semanticSegments`, `rawSignals`, `userLocationProfile` | **strings** `"50.0506312°, 14.3439906°"` (Unicode degree sign) | ISO-8601 |

Vocabulary mismatches: activity `IN_VEHICLE` (Records) vs `DRIVE` (Semantic) vs `IN_PASSENGER_VEHICLE` (phone); confidence 0–100 ints vs 0.0–1.0 floats; `accuracy` vs `accuracyMeters`. Normalize into one internal model.

MVP handles: detect what's present, dashboard card explains the 2024 situation + how to get the phone export. Map viewer is v2 (MapLibre GL JS + PMTiles offline tiles; Dawarich as reference/target).

## 4. Gmail

- Single (sometimes split) **`.mbox`** — `From ` separator lines + RFC-5322 messages, MIME bodies, base64 attachments inline. Can be tens of GB.
- **Labels live ONLY in the `X-Gmail-Labels:` header** per message (system labels like Inbox/Sent/Starred/Unread AND user labels, comma-separated, may be RFC-2047 encoded). Every standard importer flattens this → our label-aware tree is the differentiator.
- Parse strategy: single streaming pass recording `(byte_offset, byte_len, headers-of-interest)` per message; never load bodies into memory/DB. Beware `>From ` escaping (mboxrd) in bodies.
- Export: per-label `.mbox` split (Thunderbird-ready: files go in `Mail/Local Folders/`, no extension) or `.eml` folder trees.

## 5. Contacts

- **vCard `.vcf`**, split into folders by contact group + an "All Contacts" aggregate; profile photos as separate image files (also embedded `PHOTO` in some). CSV alternative exists in some configs.
- Watch: vCard 3.0, multi-valued fields, `item1.`-style grouped properties. Destination-wise universal (CardDAV). Solved format — keep the parser simple.

## 6. Calendar

- **iCal `.ics`**, one per owned calendar. Watch: recurring events (`RRULE`) — for the MVP agenda view, expand recurrences only within the displayed window; store raw `ical_blob` for lossless export.

## 7. Drive / Docs

- Google-native docs are converted: Docs→`.docx`, Sheets→`.xlsx`, Slides→`.pptx` (user-selectable alternatives: PDF/ODF/etc.). Uploaded binaries keep original form. Folder hierarchy preserved. Comments may appear as sidecar files.
- Shared-with-me files usually **omitted**. Native Google-Docs format is never available. MVP: inventory listing only.

## 8. Google Keep

- **Both JSON and HTML per note** + attachments (drawings/images as .png, audio) + `Labels.txt`. Parse JSON (title, textContent or listContent[] with checked states, color, isPinned, isArchived, labels, userEditedTimestampUsec); HTML as fallback for old exports.
- Export: Markdown (+ front-matter for color/labels/pinned) + attachments folder — Obsidian/Joplin-ready.

## 9. YouTube

- **Watch & search history: HTML or JSON — user chooses at export time. Parse both.** Folder and file names are localized (`history/watch-history.html` vs `geçmiş/izleme geçmişi.html`): identify a file by its item markup (`div.outer-cell` + `mdl-typography--title`) and decide watch vs search by the item links (`youtube.com/watch?v=` vs `youtube.com/results?search_query=`), never by leaf name. JSON: array of `{header, title, titleUrl, time, subtitles[]}`. No watch-duration data exists.
- Playlists/subscriptions/comments/etc.: **CSV**. `subscriptions.csv` (en) is 3 columns — Channel Id, Channel Url, Channel Title; other languages translate the headers (`abonelikler.csv`: Kanal Kimliği, Kanal URL'si, Kanal Başlığı), so fall back to those positions when the header is unfamiliar — and never mistake the wide comment exports for subscriptions.
- Uploaded videos: original media files. Viewer-only territory → Histories tab.

## 10. Chrome

- **JSON** bookmarks, history (flat visit list: url/title/time_usec), autofill, extensions, settings — per what was synced.
- Bookmarks export path: convert to Netscape bookmarks HTML (universal import). History: viewer-only → Histories tab.

## 11. My Activity (Search etc.)

- Per-product folders under My Activity, each `MyActivity.json` (or HTML in old exports): `{header, title, titleUrl, time, products[], locationInfos[]}`. Folder and file names are localized too (`Etkinliğim/Arama/Etkinliğim.html`); detect the root by shape — one activity file per product subfolder, items carrying `div.outer-cell` + `mdl-typography--title` — and take the product label from the folder name.
- HTML item shape is identical in every language: header cell, body cell with link(s)/text lines, `<br>date<br>`. The verb may follow the link (`<a>Video</a> izlendi`, "Watched <a>Video</a>"), so build titles from the body lines minus the date line, never from "first text + link text".
- Dates are localized: `Dec 15, 2024, 4:03:00 PM MST`, `11 Ara 2022 18:00:10 GMT+03:00`, `11 Dec 2022, 18:00:10 GMT+03:00`, `11. Dezember 2022, 18:00:10 MEZ`, `11 déc. 2022, 18:00:10 UTC+1`, `11.12.2022, 18:00:10 MEZ`. `util::parse_activity_html_date` covers short/long month names for en/tr/de/fr/es/it/pt/nl, day-first and month-first order, 12h/24h, numeric dates, and GMT/UTC offsets. google_takeout_parser (MIT) has battle-tested parsing for both HTML and JSON eras — port its logic.

## 12. Minor services

- **Voice:** per-conversation HTML transcripts + JSON, MP3 voicemails/greetings, vCard for numbers → Histories tab.
- **Fit:** TCX per activity (`Activities/`) + daily/15-min CSVs (`Daily Aggregations/`). Being superseded by Health/Fitbit. → v2, export to Strava/Garmin.
- **Maps (your places):** `Saved Places.json` is GeoJSON (only source with coordinates, but buggy: zero-coords entries, missing names on custom lists); "Saved" lists as CSVs **without coordinates**; Reviews as JSON. → v2 map viewer fodder.
- **Purchases:** per-order JSON under "Purchases" (from Gmail receipts parsing by Google) → Histories tab.
- **Tasks:** single JSON (lists → tasks: title, notes, status, due, subtasks) → Histories tab.

## Destination cheat-sheet (drives Export + v2 integrations)

| Data | Strong existing home | Our MVP move |
|---|---|---|
| Photos | Immich (via immich-go), PhotoPrism | View + local organize w/ EXIF repair |
| Location | Dawarich (all 3 formats) | Detect + explain; v2 viewer/push |
| Contacts | any CardDAV (Nextcloud, Radicale) | View + clean .vcf export |
| Calendar | any CalDAV | View + .ics export |
| Drive | filesystem/Nextcloud | Inventory only |
| Mail | **none preserves labels** | Label-aware viewer + per-label mbox split ← differentiator |
| Keep | none dominant | Viewer + Markdown export |
| YouTube/Chrome/Search/Voice/Purchases/Tasks | none | **Histories tab** ← differentiator |
