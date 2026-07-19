import { useEffect, useState } from "react";
import { onIngestProgress } from "../ipc";
import type { IngestProgress } from "../types";
import { Spinner } from "./ui";

const STAGE_LABEL: Record<string, string> = {
  scan: "Reading archives",
  detect: "Detecting services",
  photos: "Pairing photos with their metadata",
  mail: "Indexing mail",
  contacts: "Reading contacts",
  calendar: "Reading calendars",
  keep: "Reading Keep notes",
  histories: "Reading histories",
  finish: "Finishing up",
};

export function IngestScreen() {
  const [p, setP] = useState<IngestProgress | null>(null);
  const [log, setLog] = useState<string[]>([]);

  useEffect(() => {
    const un = onIngestProgress((prog) => {
      setP(prog);
      if (prog.note) {
        setLog((l) => (l[l.length - 1] === prog.note ? l : [...l.slice(-7), prog.note]));
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, []);

  const pct = p && p.total > 0 ? Math.min(100, Math.round((p.done / p.total) * 100)) : null;

  return (
    <div className="h-full flex items-center justify-center bg-parchment">
      <div className="w-full max-w-md px-8 text-center fade-up">
        <div className="mx-auto mb-6 flex items-center justify-center">
          <Spinner size={34} />
        </div>
        <h2 className="text-xl font-semibold mb-2">
          {STAGE_LABEL[p?.stage ?? "scan"] ?? "Working…"}
        </h2>
        <p className="text-sm text-ink-soft mb-6 truncate" title={p?.archive}>
          {p?.archive ?? "Getting started…"}
        </p>
        <div className="h-2.5 bg-parchment-deep rounded-full overflow-hidden mb-2">
          <div
            className={`h-full bg-clay rounded-full transition-all duration-300 ${pct === null ? "shimmer w-1/3" : ""}`}
            style={pct !== null ? { width: `${pct}%` } : undefined}
          />
        </div>
        <div className="text-[12px] text-ink-faint mb-8">
          {p && p.total > 0 ? `${p.done.toLocaleString()} / ${p.total.toLocaleString()}` : "…"}
        </div>
        <div className="text-left text-[12px] text-ink-faint space-y-1 min-h-[8rem]">
          {log.map((line, i) => (
            <div key={i} className={i === log.length - 1 ? "text-ink-soft" : ""}>
              {line}
            </div>
          ))}
        </div>
        <p className="text-[12px] text-ink-faint mt-4">
          Your archives are only being read — never changed. This happens once; next time
          opens instantly.
        </p>
      </div>
    </div>
  );
}
