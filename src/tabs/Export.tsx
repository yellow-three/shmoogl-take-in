import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { openPath } from "@tauri-apps/plugin-opener";
import {
  exportLastReport,
  exportStart,
  getServices,
  onExportDone,
  onExportError,
  onExportProgress,
} from "../ipc";
import type { ExportConfig, ExportProgress, ExportReport, ServiceInfo } from "../types";
import { Card, Spinner } from "../components/ui";
import { IconCheck, IconExport, IconFolder, IconWarn } from "../icons";

type Phase = "configure" | "running" | "done" | "error";

export function ExportTab() {
  const [services, setServices] = useState<ServiceInfo[] | null>(null);
  const [dest, setDest] = useState<string>("");
  const [phase, setPhase] = useState<Phase>("configure");
  const [progress, setProgress] = useState<ExportProgress | null>(null);
  const [progressLog, setProgressLog] = useState<string[]>([]);
  const [report, setReport] = useState<ExportReport | null>(null);
  const [errorMsg, setErrorMsg] = useState("");

  const [cfg, setCfg] = useState({
    photos: true,
    photosPreferEdited: true,
    photosKeepOriginals: true,
    mail: true,
    mailFormat: "mbox" as const,
    contacts: true,
    calendar: true,
    keep: true,
    histories: true,
  });

  useEffect(() => {
    getServices().then(setServices);
    exportLastReport().then(setReport);
    const subs = [
      onExportProgress((p) => {
        setProgress(p);
        if (p.note)
          setProgressLog((l) => (l[l.length - 1] === p.note ? l : [...l.slice(-200), p.note]));
      }),
      onExportDone(() => {
        setPhase("done");
        exportLastReport().then(setReport);
      }),
      onExportError((m) => {
        setPhase("error");
        setErrorMsg(m);
      }),
    ];
    return () => {
      subs.forEach((p) => p.then((un) => un()));
    };
  }, []);

  const has = (kind: string) =>
    services?.some((s) => s.kind === kind && s.itemCount > 0) ?? false;

  const start = async () => {
    if (!dest) return;
    setProgressLog([]);
    setProgress(null);
    setPhase("running");
    const config: ExportConfig = { dest, ...cfg };
    try {
      await exportStart(config);
    } catch (e) {
      setPhase("error");
      setErrorMsg(String(e));
    }
  };

  if (services === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  const anySelected =
    (cfg.photos && has("photos")) ||
    (cfg.mail && has("mail")) ||
    (cfg.contacts && has("contacts")) ||
    (cfg.calendar && has("calendar")) ||
    (cfg.keep && has("keep")) ||
    cfg.histories;

  return (
    <div className="h-full overflow-y-auto">
      <div className="max-w-3xl mx-auto px-8 py-8">
        <h1 className="text-2xl font-semibold tracking-tight mb-1">Export</h1>
        <p className="text-sm text-ink-soft mb-7">
          Write a cleanly organized copy of your data. The source archives are never
          touched.
        </p>

        {phase === "configure" && (
          <>
            <Card className="p-5 mb-4">
              <div className="text-[13px] font-semibold mb-3">Where to</div>
              <div className="flex items-center gap-3">
                <button
                  onClick={async () => {
                    const d = await open({ directory: true, title: "Pick an output folder" });
                    if (typeof d === "string") setDest(d);
                  }}
                  className="inline-flex items-center gap-2 bg-parchment-deep hover:bg-line text-ink px-4 py-2 rounded-xl text-[13px] transition-colors"
                >
                  <IconFolder size={16} />
                  Choose folder…
                </button>
                <span className="text-[13px] text-ink-soft truncate selectable">
                  {dest || "No folder chosen yet"}
                </span>
              </div>
            </Card>

            <Card className="p-5 mb-4">
              <div className="text-[13px] font-semibold mb-3">What to export</div>
              <div className="space-y-3">
                <Toggle
                  label="Photos & videos"
                  hint="YYYY/MM folders — dates, GPS and descriptions written into the files themselves"
                  checked={cfg.photos}
                  disabled={!has("photos")}
                  onChange={(v) => setCfg((c) => ({ ...c, photos: v }))}
                />
                {cfg.photos && has("photos") && (
                  <div className="ml-7 space-y-2">
                    <Toggle
                      small
                      label="Prefer edited versions"
                      hint="When Google kept both, the edited photo is the main copy"
                      checked={cfg.photosPreferEdited}
                      onChange={(v) => setCfg((c) => ({ ...c, photosPreferEdited: v }))}
                    />
                    <Toggle
                      small
                      label="Keep originals alongside"
                      hint="Originals land in an 'originals' subfolder"
                      checked={cfg.photosKeepOriginals}
                      onChange={(v) => setCfg((c) => ({ ...c, photosKeepOriginals: v }))}
                    />
                  </div>
                )}
                <Toggle
                  label="Mail"
                  hint="One .mbox file per Gmail label — imports into Thunderbird with your folders intact"
                  checked={cfg.mail}
                  disabled={!has("mail")}
                  onChange={(v) => setCfg((c) => ({ ...c, mail: v }))}
                />
                <Toggle
                  label="Contacts"
                  hint="Cleaned .vcf files"
                  checked={cfg.contacts}
                  disabled={!has("contacts")}
                  onChange={(v) => setCfg((c) => ({ ...c, contacts: v }))}
                />
                <Toggle
                  label="Calendar"
                  hint=".ics files, unchanged"
                  checked={cfg.calendar}
                  disabled={!has("calendar")}
                  onChange={(v) => setCfg((c) => ({ ...c, calendar: v }))}
                />
                <Toggle
                  label="Keep notes"
                  hint="Markdown files with attachments — drop straight into Obsidian"
                  checked={cfg.keep}
                  disabled={!has("keep")}
                  onChange={(v) => setCfg((c) => ({ ...c, keep: v }))}
                />
                <Toggle
                  label="Histories"
                  hint="Tidy CSV + JSON per category"
                  checked={cfg.histories}
                  onChange={(v) => setCfg((c) => ({ ...c, histories: v }))}
                />
              </div>
            </Card>

            <button
              onClick={start}
              disabled={!dest || !anySelected}
              className="inline-flex items-center gap-2.5 bg-clay hover:bg-clay-deep disabled:opacity-50 text-white font-medium px-6 py-3 rounded-2xl shadow-lift transition-colors"
            >
              <IconExport size={18} />
              Start export
            </button>
          </>
        )}

        {phase === "running" && (
          <Card className="p-6">
            <div className="flex items-center gap-3 mb-4">
              <Spinner />
              <div className="font-medium">{progress?.stage ?? "Starting…"}</div>
            </div>
            {progress && progress.total > 0 && (
              <div className="h-2 bg-parchment-deep rounded-full overflow-hidden mb-2">
                <div
                  className="h-full bg-clay transition-all"
                  style={{ width: `${Math.round((progress.done / progress.total) * 100)}%` }}
                />
              </div>
            )}
            <div className="text-[12px] text-ink-faint mb-4">
              {progress && progress.total > 0
                ? `${progress.done.toLocaleString()} / ${progress.total.toLocaleString()}`
                : ""}
            </div>
            <div className="text-[12px] text-ink-faint font-mono space-y-0.5 max-h-64 overflow-y-auto selectable">
              {progressLog.map((l, i) => (
                <div key={i}>{l}</div>
              ))}
            </div>
          </Card>
        )}

        {phase === "done" && report && (
          <ReportView
            report={report}
            onOpenFolder={() => openPath(report.dest)}
            onAgain={() => setPhase("configure")}
          />
        )}

        {phase === "error" && (
          <Card className="p-6">
            <div className="flex items-center gap-2.5 text-clay-deep font-medium mb-2">
              <IconWarn size={18} /> Export failed
            </div>
            <div className="text-[13px] text-ink-soft selectable mb-4">{errorMsg}</div>
            <button
              onClick={() => setPhase("configure")}
              className="text-[13px] text-clay-deep underline underline-offset-2"
            >
              Back to settings
            </button>
          </Card>
        )}

        {phase === "configure" && report && (
          <div className="mt-8">
            <div className="text-[11px] uppercase tracking-wider text-ink-faint mb-2">
              Last export
            </div>
            <ReportView
              report={report}
              compact
              onOpenFolder={() => openPath(report.dest)}
              onAgain={() => {}}
            />
          </div>
        )}
      </div>
    </div>
  );
}

function Toggle(props: {
  label: string;
  hint?: string;
  checked: boolean;
  disabled?: boolean;
  small?: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <label
      className={`flex items-start gap-3 cursor-pointer ${props.disabled ? "opacity-40 cursor-not-allowed" : ""}`}
    >
      <input
        type="checkbox"
        checked={props.checked && !props.disabled}
        disabled={props.disabled}
        onChange={(e) => props.onChange(e.target.checked)}
        className="mt-1 w-4 h-4 accent-[#c2703e]"
      />
      <span>
        <span className={`block ${props.small ? "text-[12.5px]" : "text-[13.5px] font-medium"}`}>
          {props.label}
          {props.disabled && (
            <span className="ml-2 text-[11px] text-ink-faint font-normal">
              not in this export
            </span>
          )}
        </span>
        {props.hint && (
          <span className="block text-[12px] text-ink-faint leading-snug">{props.hint}</span>
        )}
      </span>
    </label>
  );
}

function ReportView(props: {
  report: ExportReport;
  compact?: boolean;
  onOpenFolder: () => void;
  onAgain: () => void;
}) {
  const r = props.report;
  return (
    <Card className="p-6">
      {!props.compact && (
        <div className="flex items-center gap-2.5 text-sage font-medium mb-4">
          <IconCheck size={18} /> Export complete
        </div>
      )}
      <div className="space-y-3 mb-5">
        {r.sections.map((s) => (
          <div key={s.name}>
            <div className="flex items-baseline gap-3">
              <span className="text-[13.5px] font-medium">{s.name}</span>
              <span className="text-[12px] text-ink-faint">
                {s.written.toLocaleString()} written
                {s.skipped > 0 && ` · ${s.skipped.toLocaleString()} skipped`}
              </span>
            </div>
            {s.notes.length > 0 && (
              <ul className="text-[12px] text-ink-soft mt-1 space-y-0.5 list-disc ml-5 selectable">
                {s.notes.slice(0, props.compact ? 3 : 50).map((n, i) => (
                  <li key={i}>{n}</li>
                ))}
              </ul>
            )}
          </div>
        ))}
      </div>
      <div className="flex gap-3">
        <button
          onClick={props.onOpenFolder}
          className="inline-flex items-center gap-2 bg-parchment-deep hover:bg-line text-ink px-4 py-2 rounded-xl text-[13px] transition-colors"
        >
          <IconFolder size={15} />
          Open folder
        </button>
        {!props.compact && (
          <button
            onClick={props.onAgain}
            className="text-[13px] text-clay-deep underline underline-offset-2"
          >
            Export again
          </button>
        )}
      </div>
    </Card>
  );
}
