# SESSION CONTEXT — Planning Session Record (July 16, 2026)

Zero-context-loss handoff: how every decision was made, plus the three research reports near-verbatim. If a build-session question isn't answered in the other docs, the answer (or the reasoning to derive it) is probably here.

## Decision log

1. **Original idea (Andrew):** an app that takes Google Takeout output (odd metadata files + zips) and gives options to import into different services — self-hosted, local download/sort in usable format, or integrated in-app readers for data with no self-host option (like Maps). Web landing page for marketing; core app on desktop because of file manipulation/upload realities. Cross-platform (3 major OSes), "proper app, not a hacked-together python script." Guiding mentality: **less is more** — a clean, delightful MVP over a broad shallow one ("photos, contacts, and mail, only on Windows, but cleanly and with delight" beats fully-featured-but-mediocre).
2. **Name:** candidates were take-in, shmoogl, googleshmoogle. Claude flagged trademark risk on "google" in a name and recommended take-in. **Andrew chose: "Shmoogl Take-In"** (both, lol). Repo slug `shmoogl-take-in`.
3. **THE PIVOT (Andrew, mid-session):** *"I want this project to start as a 'google takeout viewer' more than a migrater. Both would be great to have, but as an MVP, viewer is preferred. It also means we don't have to deal with so many custom integrations and we can sort out the data beforehand so when we do integrate, it's controlled by us."* This became the product's spine.
4. **MVP data types (Andrew):** Photos, Contacts + Calendar, Mail (mbox), Google Keep, **plus a built-in "Histories" tab** unifying search history, YouTube history, purchase history, call history, Android configs, "and all others."
5. **First OS: Windows** (the home build machine). Cross-platform architecture from day one; macOS/Linux polish later.
6. **Destination for MVP (Andrew):** local organize/export **with user-selectable output locations** + the lightweight built-in viewer. *"Easy click and go GUI. Plug and play, or view in the app itself. Not much custom config or fiddling — if they want that, they already have the raw files."* Asked whether a lightweight open-source "local Immich" exists to run off the files; research answer: embedding a gallery server (PiGallery2 etc.) inside a desktop app costs more than building a simple virtualized grid — **decision: build the grid in-app.**
7. **Homelab context:** Andrew runs/plans Immich, Nextcloud, others (TrueNAS box mid-rebuild as of July 2026); interested in MultCloud-style cloud-to-cloud breadth eventually (research points to rclone as the open-source engine). All v2.
8. **Stack: Tauri 2.x** confirmed by Andrew after research (recommendation rationale in ARCHITECTURE.md; Wails/Go was runner-up because the Takeout ecosystem is Go; Electron rejected as too heavy for "lean and delightful").
9. **Deliverable of this session:** this docs package in `Desktop/Fable Google Takeout/`, complete enough to start the build cold on the home Windows machine. No landing-page demo built here (no Takeout files on this Mac); LANDING-PAGE-BRIEF.md instead.
10. **Andrew's own research bookmarks** (raindrop.io collection "google take-in"): google_takeout_parser · Dawarich · Samer Albahra's "Escaping the Google Photos Ecosystem" (albahra.com/2024/07/exporting-google-photos-to-self-hosted-storage) · Web Apps SE "How to programmatically create/download Google Takeout archive?" (webapps.stackexchange.com/questions/123300) — the last one seeded the ROADMAP v2 item to investigate Google's official **Data Portability API** (2024) for in-app export triggering.

---

# Research Report 1 — Prior Art (verbatim)

## The closest existing thing: Timelinize

**Timelinize** (github.com/timelinize/timelinize) is by far the nearest match to the user's proposed app, and it's Matt Holt's (of Caddy fame) successor to his older, now-deprecated `timeliner`.

- **What it does:** Cross-platform desktop app that ingests personal data from many sources into a single local timeline, indexed in SQLite with files stored on disk organized by date. It recognizes entities (people, pets, orgs) across sources for cross-source filtering. Crucially, it ingests archives *in their original format* — you point it at the Takeout `.zip`/`.tgz` without extracting, and it recognizes the internal structure. Has built-in viewers (timeline UI, and it handles location/map data).
- **Sources:** Google Takeout, Apple iCloud, Facebook, Instagram, Twitter/X, Strava, generic photos/videos, contacts, emails, messages, location history, health data, music history. It explicitly documents Google Photos and Google Location History as data sources.
- **Stack:** Go backend (~72%) + JS/HTML/CSS frontend (~17%) — a local web UI served by a Go binary. Windows/macOS/Linux downloads.
- **License:** AGPL-3.0 (deliberately, to prevent proprietary reuse — relevant if the user wants to fork/build on it commercially).
- **Status:** Active. v0.0.28 (Oct 17, 2025), 26 releases, ~3.6k stars. BUT: explicitly pre-alpha/unstable — the schema changes between versions and **requires full re-import on upgrade**. Not yet a polished consumer product.
- **Gap remaining:** It's a timeline/archive viewer, not a "route each data type to a self-hosted service" tool. It pulls everything *into its own store*; it does not export/push into Immich, Nextcloud, a mail server, etc. Stability and UX are rough. The user's "route to (a) self-hosted, (b) organized local files, (c) built-in viewer" routing concept is genuinely distinct from Timelinize's "everything into one local timeline" model.

## Photos (most mature category by far)

- **immich-go** (github.com/simulot/immich-go) — Single Go binary, no Node/Docker. The de-facto standard for Google Photos Takeout → Immich. Intelligently matches photos to their JSON sidecars, preserves albums/descriptions/GPS, stacks bursts, handles RAW+JPEG, dedupes, and handles the newer `.supplemental-metadata.json` naming. Also does iCloud takeout, Picasa, local folders/zips, and server-to-server Immich migration. **AGPL-3.0**, very active (v0.32.0 June 2026, ~6.5k stars, 118 releases), Win/Mac/Linux/FreeBSD. This is the best-in-class photo path and should be *integrated, not rewritten*.
- **GooglePhotosTakeoutHelper (GPTH)** (github.com/TheLastGimbus/GooglePhotosTakeoutHelper) — Popular (5.5k+ stars, 160k+ downloads), Dart, organizes Takeout into a chronological folder tree (the "organized local files" use case). **But effectively unmaintained/stale**: last release Sept 2023, ~78 open issues unanswered, breaks on the new `.supplemental-metadata.json` naming, doesn't write EXIF (only filesystem timestamps), and silently drops photo descriptions. A community fork **GooglePhotosTakeoutHelper_Neo** (Xentraxx) is trying to modernize it.
- Smaller fixers: GooglePhotosMatcher (anderbggo), GoogleTakeoutPhotoFixer (JeppeKlitgaard), GooglePhotosExportOrganizer, treymo/google-takeout-helper — all narrow, hobby-scale.

## Location History / Timeline

- **Dawarich** (github.com/Freika/dawarich, dawarich.app) — Actively developed self-hosted Google Timeline replacement with a web map UI. Imports the 3 Google Takeout location formats (Semantic Location History, Records.json, mobile `location-history.json`), plus OwnTracks `.rec`, GPX, GeoJSON. Integrates with Immich/Photoprism for geotagged photos. This is the best target for the "no good self-host target → built-in viewer/service" bucket for maps/timeline. Also relevant: **OwnTracks** as the format/ecosystem.

## Mail (mbox)

No polished dedicated tool — this is a **gap**. The standard path is Thunderbird + the **ImportExport Tools NG** add-on to import Takeout `.mbox`. Known pain: large mbox files freeze/crash Thunderbird, folder hierarchy (Gmail labels) isn't preserved, metadata loss. Plenty of paid conversion utilities (BitRecover, SysTools) exist but are Windows-only closed shareware. Self-hosted mail-archive targets (Mailpiler, etc.) exist but there's no clean Takeout→archive pipeline.

## Contacts / Calendar

Largely a solved-by-standards, unglamorous path — Takeout already exports vCard (`.vcf`) and iCal (`.ics`), which import directly into **Nextcloud** Contacts/Calendar via its built-in importers. Python `vobject` parses vCards. No dedicated app needed; the user's app would just need to route the files and maybe clean them.

## Keep notes

Several small converters, all hobby-scale: **google-keep-convert** (francois-ferrandis), **keep-to-joplin** (cookiebinary1), **Google-Keep-to-Joplin** (keshavsapra), and a **Joplin plugin** "Google Keep To Joplin." Targets are Joplin/Markdown/Nextcloud Notes. Fragmented, no dominant tool.

## General-purpose parsers/libraries (best building blocks)

- **google_takeout_parser** (github.com/purarue/google_takeout_parser) — Python, **MIT license**, actively maintained (v0.1.13 June 2025, ~135 stars). Parses Activity, Chrome history, Play installs, **Keep, Location (semantic + standard), YouTube history/comments/likes**, and handles **both legacy HTML and new JSON** Takeout formats. This is the strongest permissively-licensed foundation for parsing the "misc" data types. (Note: it's the maintained fork of the older `seanbreckenridge/google_takeout_parser`.)
- Commercial/web: **TakeoutReader** (takeoutreader.com) — browser-based, private, turns JSON into readable reports (viewer only). **4n6 Google Takeout Viewer** and BitRecover's "Takeout to New Account" tool — Windows forensic/migration shareware.

## Assessment: is there whitespace?

**Yes, there's a real gap.** No existing product does the user's core idea — a single cross-platform desktop app that *fans Takeout data out to the right destination per type* (self-hosted service vs. organized local files vs. built-in viewer). The landscape is instead a pile of single-purpose tools:
- Timelinize is the only holistic app, but it's a *sink* (everything into its own timeline store), not a *router*, and it's pre-alpha/AGPL.
- Every mature piece is siloed by data type (immich-go for photos, Dawarich for location, converters for Keep, standards-import for contacts/calendar).

**Build-on vs. rewrite recommendation:** Do NOT rewrite the hard parts. The app's real value is orchestration + routing UX. Concretely:
- **Photos:** shell out to / embed **immich-go** for the Immich path; borrow GPTH_Neo's approach only for the "organized local folders" path (or write a thin EXIF-writing organizer since GPTH itself is dead).
- **Location:** target/integrate **Dawarich** (or emit OwnTracks/GPX) rather than building a map viewer from scratch — though a built-in read-only map viewer is a reasonable "no self-host" fallback.
- **Parsing the long tail (Keep, YouTube, activity, contacts, calendar):** build on **google_takeout_parser** (MIT — no license friction, unlike the AGPL of Timelinize/immich-go/Dawarich).
- **Mail:** genuine greenfield — mbox → (Thunderbird profile | Maildir | self-hosted archive) with label/folder preservation is underserved and would be a differentiator.
- **Contacts/Calendar:** trivial passthrough to Nextcloud; low effort, include for completeness.

**License caveat:** the three best integration targets (Timelinize, immich-go, Dawarich) are all **AGPL-3.0**. Embedding vs. shelling-out-to-separate-binary has very different licensing implications for a proprietary/commercial app. The MIT-licensed `google_takeout_parser` is the only major building block without that constraint.

Key URLs: github.com/timelinize/timelinize · timelinize.com · github.com/simulot/immich-go · github.com/TheLastGimbus/GooglePhotosTakeoutHelper (+ fork Xentraxx/GooglePhotosTakeoutHelper_Neo) · github.com/Freika/dawarich · dawarich.app · github.com/purarue/google_takeout_parser · takeoutreader.com · github.com/francois-ferrandis/google-keep-convert · github.com/cookiebinary1/keep-to-joplin · Thunderbird ImportExportTools NG

---

# Research Report 2 — Takeout Format Landscape (verbatim)

*(The full per-service detail was normalized into FORMATS.md — which is the canonical copy. Additional citations preserved here:)*

- General mechanics: support.google.com/accounts/answer/3024190 · sequr.be/blog/2025/11/extracting-multipart-tgz-archive-from-google-takeout · locationhistoryformat.com/guides/general-structure
- Photos: metadatafixer.com/learn/google-takeout-json-files-explained · github.com/simulot/immich-go · devroom.io/2024/03/21/import-google-photos-takeout-into-immich · support.google.com/photos/thread/328281808 (omitted JSON acknowledged)
- Location: locationhistoryformat.com/reference/semantic · dawarich.app/blog/whats-inside-your-google-timeline-export · dawarich.app/docs/getting-started/import-existing-data · timelinize.com/docs/data-sources/google-location-history
- Gmail: cloudmailin.com/blog/extracting-emails-from-gmail-with-google-takeout-and-mbox · github.com/f00b4r0/gmail-mboxsplitter · forensiksoft.com/blog/convert-gmail-takeout-labels
- Drive: developers.google.com/workspace/drive/api/guides/ref-export-formats · support.google.com/docs/thread/263748871
- Keep: medium.com/@mark.reuter/google-keep-four-ways-to-export-data-abc06e8b22f7 · github.com/tpwo/google-keep-extractor · github.com/orgs/usememos/discussions/1705
- YouTube: portmap.dtinit.org/articles/watch-history2.md · gist.github.com/hazycora/bc41e673aff4c9c7846d80e145574285
- Chrome: gist.github.com/monperrus/a89781ffe69588cabe64fa60b92e89f7
- Minor: support.google.com/voice/answer/10130510 · howtogeek.com/694075/how-to-export-your-google-fit-data · takeout-tools.com/blog/google-maps-saved-places-to-geojson-guide

Headline facts (canonical detail in FORMATS.md): zip 4 GB / tgz 50 GB split parts forming one corpus with cross-part sidecar separation; localized folder names; `archive_browser.html` unreliable; Photos sidecar naming era-change + 46-char truncation; Location's three incompatible schemas + 2024 on-device migration; Gmail labels only in `X-Gmail-Labels`; Keep dual JSON+HTML; YouTube history user-choice HTML/JSON; destination summary mapping weak-destination data onto the Histories tab concept.

---

# Research Report 3 — Desktop Stack (verbatim)

## Requirements driving the choice
Streaming reads of multi-GB Takeout zips (no full extraction), JSON/mbox/vCard/iCal parsing, bulk file ops + EXIF writing, HTTP uploads (Immich REST, Nextcloud WebDAV), a map view for location history, polished native feel, solo dev wanting a lean MVP. The load-bearing constraint: **heavy file I/O must run off the UI thread** in a compiled/native layer, while the map + rich UI is easiest in a webview.

## Tauri 2.x
- 2.0 stable late 2024; adoption up ~35% YoY; common greenfield default if the team can absorb Rust. Real migrations (Hoppscotch, Fluxzy) report large wins. Caveat: pin exact versions (minors have carried breaking changes); multi-webview still flagged unstable.
- ~600 KB core, 3–15 MB installers, ~30–40 MB idle RAM, sub-0.5s startup.
- Rust I/O: `rc-zip` (v4+ streaming decompression, sans-io, blocking/async) and `async_zip` (seek/stream/in-memory). EXIF write: `little_exif` pure Rust (JPEG/PNG/HEIF/AVIF/TIFF/WebP); `rexiv2` more capable but links C libs; `kamadak-exif` read-only. mbox/vCard/iCal: weakest ecosystem spot — smaller crates or hand-rolling.
- Sidecars first-class: `externalBin` bundles per-target-triple binaries (ship **exiftool** as vendored sidecar), run via `app.shell().sidecar()` with capability permission.
- Auto-update best-in-class: signed manifest, differential updates, tiny payloads.
- Pain: Rust curve; OS webview (WKWebView/WebView2/WebKitGTK) → Linux WebKitGTK is the sore spot; MapLibre WebGL the likeliest quirk.

## Electron
- Battle-tested; Node covers everything: `yauzl` (random-access streaming zip), `exiftool-vendored` (ships binary, stay-open process), mature mbox/vCard/iCal npm.
- Cost: 100 MB+ installers, 200–300 MB idle RAM, 1–2s startup; heavy work needs worker threads.
- Most mature release engineering (`electron-updater`, signing that "just works"); bundled Chromium renders identically everywhere (best for maps).

## Flutter desktop
Viable but poor fit: no native streaming-zip/EXIF-write ecosystem → FFI bridges for exactly this app's core competency, plus engine bloat.

## Go + Wails
Uniquely relevant: **immich-go** and **go-mbox** mean much of the hardest logic exists as reusable Go; `archive/zip` streams natively. Catch: v2 stable but **v3 alpha**; smaller ecosystem; same OS-webview caveats. Compelling if fluent in Go.

## .NET MAUI / Avalonia
Avalonia credible (Skia-rendered, consistent, stable 11.0); MAUI has **no official Linux desktop**. Both = C# + thinner ecosystem for zip/EXIF/mbox.

## Map view (any webview stack)
**MapLibre GL JS + PMTiles** — single static `.pmtiles` file, fully offline, no tile server. Proven in Tauri (inro-digital/tauri-offline-maps; GeoLibre full Tauri v2 GIS app). Identical under Tauri/Electron; only risk is WebGL on Linux WebKitGTK.

## Code signing (per-OS, stack-independent)
- macOS: Apple Developer $99/yr; notarization required.
- Windows: **Azure Trusted Signing ~$9.99/mo** — now open to self-employed individuals (US/CA/EU/UK), cloud-based, CI-friendly; avoids $200–400/yr EV cert + hardware token.
- Budget ~$99/yr + ~$10/mo.

## Recommendation matrix (abridged)
| Criterion | Tauri | Electron | Wails | Flutter | Avalonia |
|---|---|---|---|---|---|
| Lean/polish | High | Low | High | Med | High |
| Heavy I/O | Excellent (Rust) | Good | Excellent (Go) | FFI needed | Good |
| Takeout code reuse | little | some | **immich-go direct** | little | little |
| Render consistency | webview roulette (Linux) | best | webview roulette | own renderer | own renderer |
| Auto-update | best built-in | most battle-tested | improving | manual | manual |

## Verdict
**Tauri 2.x** — the only option delivering lean, polished, auto-updating native feel AND compiled-layer multi-GB zip streaming + EXIF work that never blocks the UI, with the smallest binaries and simplest update pipeline for a solo dev. Accepted costs: Rust curve, Linux WebKitGTK QA. Fork-question: if fluent in Go and not Rust → Wails (immich-go/go-mbox reuse, accepting v3 alpha). Fastest-possible-MVP fallback → Electron.

Key URLs: v2.tauri.app/blog/tauri-20 · github.com/bearcove/rc-zip · lib.rs/crates/async_zip · docs.rs/little_exif · v2.tauri.app/develop/sidecar · gethopp.app/blog/tauri-vs-electron · npmjs.com/package/exiftool-vendored · github.com/inro-digital/tauri-offline-maps · github.com/saikosis/geolibre · techcommunity.microsoft.com (Trusted Signing individuals) · digitalapplied.com/blog/desktop-apps-web-stack-tauri-electron-deno-wails-2026
