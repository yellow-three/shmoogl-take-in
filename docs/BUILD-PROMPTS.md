# BUILD PROMPTS — Shmoogl Take-In

Sequenced milestones for the home build session with Claude Code. Each prompt is copy-pasteable; each ends with acceptance criteria — **don't advance until they pass against a real Takeout export.** Adjust paths/details as needed. Keep `docs/` (this package) in the repo so Claude can read FORMATS.md etc. directly.

**Before starting:** have a real multi-part Takeout export on disk (request at takeout.google.com days in advance — include Photos, Mail, Contacts, Calendar, Keep, YouTube, Chrome, My Activity). Install: Rust (rustup), Node LTS, and Tauri 2 prerequisites for Windows (WebView2 is preinstalled on Win 11; VS Build Tools C++ workload).

---

## Prompt 0 — Scaffold

> Read docs/PRD.md and docs/ARCHITECTURE.md. Scaffold a Tauri 2.x app named "Shmoogl Take-In" (identifier com.shmoogl.takein, repo slug shmoogl-take-in) with a React + TypeScript + Tailwind frontend and TanStack Virtual available. Pin exact versions of tauri, tauri-cli, and all @tauri-apps packages in Cargo.toml/package.json (no ^ ranges — Tauri minors have broken things before). Set up: rusqlite (bundled), serde/serde_json, tracing for logs. Create the tab shell UI: Dashboard | Photos | Mail | Contacts | Calendar | Keep | Histories | Export, with empty states. Dev-mode window title should show the app name. Add a basic `just`/npm script for dev and build. Acceptance: `npm run tauri dev` opens the app with all 8 tabs and a friendly empty state telling me to pick a Takeout folder.

## Prompt 1 — Ingest engine (the foundation)

> Read docs/FORMATS.md §1 carefully — especially: multi-part zips are ONE logical corpus, and folder names are localized so service detection must be structural. Build the ingest engine in Rust: user picks a folder (Tauri dialog); find all takeout-*.zip parts (and bare extracted folders); stream-index every archive entry with rc-zip (path, size, crc32) into SQLite using the schema in docs/ARCHITECTURE.md; then run structural service detection. Emit progress events to the frontend ({stage, archive, done, total}) and render a progress screen. The index lives in the app data dir, is persistent across launches, and is disposable (a "Re-scan" button drops and rebuilds it). Memory must stay bounded (streaming, no full-archive loads). Acceptance: pointing it at my real multi-part export indexes every archive without extracting anything, survives app restart with instant reopen, and lists detected services with file counts. Test also: a folder with one part missing → clear warning, not a crash.

## Prompt 2 — Dashboard

> Build the Dashboard tab: one card per detected service showing item count, total size, and date range, plus health notes (e.g. "N photos have no metadata sidecar", "Location History folder present but empty — post-2024 Google exports Timeline from your phone; card links to instructions", "Mail: 1 mbox, N messages" once Prompt 4 lands). Cards for services we don't deep-parse yet (Drive etc.) show inventory-level info. Warm, calm design — docs/PRD.md product principles apply. Acceptance: dashboard accurately summarizes my real export at a glance and the health notes are true.

## Prompt 3 — Photos pipeline + viewer (the crown jewel)

> Read docs/FORMATS.md §2 in full — the sidecar-matching minefield is the whole game. Build: (a) the photos parser — pair every media file with its JSON sidecar across ALL archive parts, handling the .supplemental-metadata naming era, the ~46-char truncation variants (fuzzy suffix match), extension-in-basename inconsistency, the (1) duplicate-number quirk, -edited copies (localized suffix), motion photo components, and missing sidecars with the documented fallback chain (sidecar → EXIF → filename pattern → mtime), recording provenance per item; (b) a lazy thumbnailer (image + fast_image_resize) caching by content hash, reading bytes straight from the zips via range reads; (c) the Photos tab — virtualized grid with a timeline scrubber, detail view showing the merged metadata and its provenance, edited/original toggle. Register a takein:// custom protocol to stream media from archives. Acceptance: my full library scrolls at 60fps; spot-check 20 photos whose files have no EXIF date but show correct taken-dates from sidecars; at least one truncated-sidecar variant and one cross-archive pairing verified working (log them).

## Prompt 4 — Mail viewer

> Read docs/FORMATS.md §4. Build the streaming mbox indexer: one pass over the mbox recording (byte_offset, byte_len, Message-ID, Date, From, Subject, X-Gmail-Labels) per message into SQLite — bodies are NEVER copied into the DB, read on demand by offset. Materialize the label tree from X-Gmail-Labels (comma-separated, may be RFC-2047 encoded; system labels like Inbox/Sent/Starred become top-level folders). Mail tab: folder tree → virtualized message list → reader pane rendering text/HTML parts (sanitized, remote images blocked) with attachment listing via mail-parser. Acceptance: my full Gmail mbox indexes without memory blowup, every user label appears as a folder, opening any message is instant, and message counts per label look plausible vs Gmail.

## Prompt 5 — Contacts + Calendar viewers

> Read docs/FORMATS.md §5–6. Parse vCards (groups from folder structure, embedded and sibling photos) and ICS files (store raw ical_blob; expand RRULE recurrences only within the viewed window). Contacts tab: grouped, searchable list with detail cards and photos. Calendar tab: per-calendar agenda list grouped by month with a calendar picker. Acceptance: my contacts show with photos and groups intact; calendar shows my real events including a known recurring one landing on correct dates.

## Prompt 6 — Keep viewer

> Read docs/FORMATS.md §8. Parse Keep notes preferring JSON (title, text/list content with checkbox states, color, pinned, archived, labels, edit timestamp) with HTML fallback, attachments included. Keep tab: masonry-ish grid honoring note colors, pinned-first, label filter, note detail with attachments inline. Acceptance: my real notes render with correct colors/pins/checklists and attachments open.

## Prompt 7 — Histories tab

> Read docs/FORMATS.md §9–12, and port format logic from google_takeout_parser (MIT, github.com/purarue/google_takeout_parser) where useful — it handles both the legacy-HTML and new-JSON eras of My Activity and YouTube. Build parsers into the unified history_items table for: My Activity/Search, YouTube watch+search history (BOTH the HTML and JSON export variants), Chrome history + bookmarks, Purchases, Google Voice (calls/texts/voicemails incl. MP3 playback), Tasks. Histories tab: category sidebar, date-filterable virtualized list, sensible per-category rendering (favicon/urls for Chrome, thumbnails/links for YouTube, audio player for voicemails). Acceptance: each category present in my export renders and date-filters correctly; a YouTube history exported as HTML parses just as well as JSON (test by re-exporting one small service with the other format if needed).

## Prompt 8 — Export engine

> Read docs/PRD.md §4 (Export) and docs/FORMATS.md destination cheat-sheet. Build the Export tab: pick data types + output folder(s); engine writes cleanly organized output with a live progress log and a final report (written/skipped/why): Photos → YYYY/MM tree with EXIF written from sidecars via little_exif (DateTimeOriginal, GPS, description), exiftool sidecar binary (bundle via Tauri externalBin) for videos/exotic formats; edited-vs-original policy toggle. Mail → per-label .mbox files (Thunderbird-compatible) or .eml trees. Contacts → cleaned .vcf; Calendar → .ics passthrough. Keep → Markdown + front-matter + attachments folder. Histories → tidy CSV + JSON per category. Source archives are NEVER modified. Acceptance: full export of my real data completes; 20 random exported photos show correct EXIF in Windows Properties AND exiftool; an exported per-label mbox imports into Thunderbird with the right message count; a Keep note opens correctly in Obsidian.

## Prompt 9 — Polish + package

> Polish pass: first-run experience, empty states, error toasts with copyable details, keyboard navigation, app icon, About screen (version, licenses/attributions incl. google_takeout_parser port and exiftool). Wire Tauri updater against a GitHub Releases manifest (keys generated and stored safely). Build NSIS installer + portable exe. Acceptance: clean install on a machine (or VM) that has never seen the dev environment; full flow zips→browse→export works from the installed build; installer is under ~20 MB.

## Prompt 10 — Dogfood audit (run before showing anyone)

> Act as a skeptical QA engineer. Walk the entire app against my export and docs/PRD.md acceptance stories 1–5, logging every rough edge: wrong data, slow interaction, confusing state, ugly screen. Then fix the top 10 by impact. Acceptance: the five PRD user stories all pass, honestly.

---

### Session tips

- Keep prompts 1 and 3 sacred — they're the foundation and the crown jewel. If time is short, cut from 7 (Histories categories) first, then 6.
- After each milestone: commit, and jot deviations from these docs back into them (the docs are the spec; keep them true).
- If a real-export quirk contradicts FORMATS.md, trust the export, fix the doc.
