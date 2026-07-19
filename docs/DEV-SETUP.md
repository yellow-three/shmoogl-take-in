# DEV-SETUP — how this machine builds Shmoogl Take-In

*(Written during the build session, July 18, 2026. Machine: Andrew's home
Windows 11 box, no admin elevation available.)*

## Toolchain: portable MSVC without Visual Studio

Visual Studio Build Tools could not be installed (UAC prompts need an
interactive user). The repo builds with a fully portable, per-user toolchain:

| Piece | Where | What it provides |
|---|---|---|
| Rust 1.96 MSVC (standalone MSI, preinstalled) | `C:\Program Files\Rust stable MSVC 1.96` | rustc/cargo |
| LLVM 22.1.8 portable (`clang+llvm-*-x86_64-pc-windows-msvc.tar.xz`) | `C:\dev\toolchain\clang+llvm-22.1.8-x86_64-pc-windows-msvc` | `lld-link` (linker), `clang-cl` (C compiler for `cc` crates), `llvm-lib` (ar), `llvm-rc` (resource compiler for tauri-winres) |
| Windows SDK + MSVC CRT via `xwin 0.9.0 splat` | `C:\dev\winsdk` | headers + import libs (um/ucrt/crt, 10.0.26100) |

All of it is wired in **`.cargo/config.toml`** (linker, `RC`, `CC`, `AR`,
`INCLUDE`, `LIB`). The only external requirement when building:
**prepend the LLVM `bin` dir to `PATH`** (npm scripts / dev shell):

```powershell
$env:PATH = "C:\dev\toolchain\clang+llvm-22.1.8-x86_64-pc-windows-msvc\bin;" + $env:PATH
npm run tauri dev
```

Notes:
- `blake3` is pinned to its `pure` feature — its MASM assembly needs `ml64.exe`
  which the portable toolchain doesn't ship. (llvm-ml could substitute, but
  pure Rust is plenty for cache-key hashing.)
- NSIS packaging is downloaded automatically by the Tauri bundler (no admin).

## Deviations from the planning docs (kept honest per BUILD-PROMPTS session tips)

1. **zip crate instead of rc-zip/async_zip** (ARCHITECTURE.md): the `zip`
   crate (v8) provides ZIP64 reading, central-directory metadata (CRC for
   free), per-entry streaming and `data_start()` offsets with the simplest
   API. The Takeout zip in hand is ZIP64 (26 GB) and reads perfectly.
2. **Mail bodies and "read from the archive on demand"** (ARCHITECTURE.md
   schema notes): random access inside a *deflate-compressed* zip member is
   not possible, so per-message offsets alone can't give instant opens.
   Reality-based strategy:
   - stored (uncompressed) mbox entries → offsets point into the zip itself;
   - deflated mbox entries → the mbox is **spooled decompressed into the
     cache once** during ingest; offsets index the spool. The spool is
     disposable cache, never the source of truth. (Andrew's 18.4 GB mbox is
     deflated → spooled; message opens are sub-millisecond.)
   A zran-style deflate checkpoint index could remove the spool later (v1.x
   idea).
3. **Calendar recurrences are materialized at parse time** (BUILD-PROMPTS
   asked for expansion "only within the displayed window"): instances are
   expanded once into the index (capped at 400 per series, horizon = now+1y)
   so the agenda can page by plain date order. The raw VEVENT blob is kept
   for lossless export. Same UX, far simpler paging.
4. **Video thumbnails are placeholder tiles** — no ffmpeg dependency in MVP.
   The grid overlays a play badge; the detail view streams the video itself.
5. **Album membership**: in this export, album folders contain only
   `metadata.json` files (no media copies), so albums exist but Takeout gave
   no member lists. Albums are matched by folder contents when Takeout does
   duplicate media into album folders; name-collided albums
   (`metadata(1).json`) are all recorded.
6. **Tailwind v4** (CSS-first config via `@theme`) — the planning docs
   predate it; no `tailwind.config.js` needed.

## Test harness

`takein-cli` (crates/takein-cli) exercises the full engine headlessly against
the real export: `ingest`, `stats`, `photos-verify`, `mail-verify`, `thumb`,
`export`, `sample`. The GUI shares 100% of the engine through takein-core.
