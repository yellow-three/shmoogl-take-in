# Shmoogl Take-In — Build Session Handoff Package

**What this is:** The complete planning package for building **Shmoogl Take-In**, a cross-platform desktop app that ingests Google Takeout exports and makes them viewable, organized, and (later) migratable. Produced in a planning session with Claude (July 16, 2026) that included three deep research passes: prior art, Takeout file formats, and tech stack.

**The one-line pitch:** *A Google Takeout viewer first, migrator second.* Point it at your pile of Takeout zips; it shows you everything inside beautifully, and exports it cleanly organized — no config, no fiddling.

## Reading order

1. **PRD.md** — vision, MVP scope, user stories, non-goals. Read this first.
2. **ARCHITECTURE.md** — Tauri 2.x design, Rust crates, data flow, index schema.
3. **FORMATS.md** — the per-service Takeout format reference. The hard-won details live here; the parsers must be built against this.
4. **PRIOR-ART.md** — every existing solution found, with licenses and integrate-vs-build calls.
5. **ROADMAP.md** — MVP → v1.x → v2.
6. **BUILD-PROMPTS.md** — sequenced, copy-pasteable prompts for the build session.
7. **LANDING-PAGE-BRIEF.md** — for the marketing page (build after the app has screenshots).
8. **SESSION-CONTEXT.md** — decision log + full research reports from the planning session. Zero-context-loss reference.

## How to run the build session (home Windows machine)

1. Copy this folder to the home machine (OneDrive, USB, or `git init` + push).
2. Create the project folder (e.g. `C:\dev\shmoogl-take-in`) and put this package in `docs/`.
3. Have a **real Google Takeout export** on disk — the multi-zip messier the better. Request one at https://takeout.google.com now; it takes hours-to-days to generate. Include Photos, Mail, Contacts, Calendar, Keep, YouTube, Chrome, My Activity.
4. Open Claude Code in the project folder and start with Prompt 0 in **BUILD-PROMPTS.md**. Each prompt is a milestone with acceptance criteria — don't move on until the criteria pass against the real export.

## Ground rules (agreed in planning)

- **Less is more.** A viewer that handles Photos, Contacts, Calendar, Mail, Keep, and Histories *cleanly and with delight* beats a broad shallow migrator. Cut scope before cutting polish.
- **Click-and-go GUI.** Plug and play or view in-app. Power users already have the raw files; don't build config surfaces for them.
- **Windows is the daily-driver test bed**; architecture stays cross-platform (Tauri) from day one.
- **Viewer first, migrator second.** Integrations (Immich, Nextcloud, Dawarich, cloud services) come in v2, built on the same parsing engine — "we sort out the data beforehand so when we do integrate, it's controlled by us."
