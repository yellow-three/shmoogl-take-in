import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { startIngest } from "../ipc";
import { IconFolder, IconSparkle } from "../icons";

export function EmptyState(props: {
  onStarted: () => void;
  error: string | null;
  clearError: () => void;
}) {
  const [busy, setBusy] = useState(false);

  const pick = async () => {
    props.clearError();
    const dir = await open({
      directory: true,
      title: "Pick the folder holding your Takeout archives",
    });
    if (typeof dir !== "string") return;
    setBusy(true);
    try {
      await startIngest(dir);
      props.onStarted();
    } catch (e) {
      setBusy(false);
      throw e;
    }
  };

  return (
    <div className="h-full flex items-center justify-center bg-parchment">
      <div className="text-center max-w-lg px-8 fade-up">
        <div className="mx-auto w-20 h-20 rounded-3xl bg-clay-soft flex items-center justify-center mb-6 shadow-card">
          <IconSparkle size={36} className="text-clay" />
        </div>
        <h1 className="text-2xl font-semibold mb-3 tracking-tight">
          Welcome to Shmoogl Take-In
        </h1>
        <p className="text-ink-soft leading-relaxed mb-8">
          Point it at the folder holding your Google Takeout downloads — the{" "}
          <span className="font-mono text-[13px] bg-parchment-deep px-1.5 py-0.5 rounded">
            takeout-*.zip
          </span>{" "}
          files. Nothing gets extracted, nothing gets modified. You'll see everything
          that's inside, beautifully.
        </p>
        {props.error && (
          <div className="mb-6 text-sm text-clay-deep bg-clay-soft rounded-xl px-4 py-3 selectable">
            {props.error}
          </div>
        )}
        <button
          onClick={pick}
          disabled={busy}
          className="inline-flex items-center gap-2.5 bg-clay hover:bg-clay-deep disabled:opacity-60 text-white font-medium px-6 py-3 rounded-2xl shadow-lift transition-colors"
        >
          <IconFolder size={19} />
          {busy ? "Starting…" : "Pick your Takeout folder"}
        </button>
        <p className="text-[12px] text-ink-faint mt-6">
          Works with multi-part exports — all parts are read as one archive.
        </p>
      </div>
    </div>
  );
}
