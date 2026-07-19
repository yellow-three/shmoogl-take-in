import { useEffect } from "react";
import { IconClose } from "../icons";

const VERSION = "0.1.0";

export function AboutModal(props: { onClose: () => void }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && props.onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [props]);

  return (
    <div
      className="fixed inset-0 z-50 bg-ink/60 flex items-center justify-center p-8"
      onClick={props.onClose}
    >
      <div
        className="max-w-md w-full bg-card rounded-2xl shadow-lift p-6 selectable"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between mb-4">
          <div className="flex items-center gap-3">
            <div className="w-10 h-10 rounded-xl bg-clay text-white flex items-center justify-center font-bold shadow-card">
              S
            </div>
            <div>
              <div className="font-semibold text-[15px]">Shmoogl Take-In</div>
              <div className="text-[12px] text-ink-faint">version {VERSION}</div>
            </div>
          </div>
          <button onClick={props.onClose} className="text-ink-faint hover:text-ink">
            <IconClose size={18} />
          </button>
        </div>
        <p className="text-[13px] text-ink-soft leading-relaxed mb-4">
          A viewer and organizer for Google Takeout exports. Your archives are read in
          place — never extracted, never modified. Works with Google Takeout exports;
          not affiliated with Google.
        </p>
        <div className="text-[11px] uppercase tracking-wider text-ink-faint mb-2">
          Standing on the shoulders of
        </div>
        <ul className="text-[12.5px] text-ink-soft space-y-1.5 mb-4">
          <li>
            <span className="font-medium">google_takeout_parser</span> (MIT, purarue) —
            format knowledge for the My Activity and YouTube HTML/JSON eras was ported
            from this project.
          </li>
          <li>
            <span className="font-medium">ExifTool</span> (Phil Harvey, Perl Artistic
            License) — bundled for writing dates into videos and exotic formats.
          </li>
          <li>
            Built with <span className="font-medium">Tauri</span>,{" "}
            <span className="font-medium">React</span> and a pile of excellent Rust
            crates (zip, rusqlite, mail-parser, little_exif, image, scraper…).
          </li>
        </ul>
        <div className="text-[11.5px] text-ink-faint">
          Local-first, forever. No telemetry, no cloud, no account.
        </div>
      </div>
    </div>
  );
}
