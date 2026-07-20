import { useCallback, useEffect, useState } from "react";
import { getState, onIngestDone, onIngestError, rescan } from "./ipc";
import type { AppState } from "./types";
import {
  IconArchiveBox,
  IconCalendar,
  IconContacts,
  IconDashboard,
  IconExport,
  IconHistories,
  IconKeep,
  IconLocation,
  IconMail,
  IconPhotos,
  IconRefresh,
} from "./icons";
import { AboutModal } from "./components/About";
import { EmptyState } from "./components/EmptyState";
import { IngestScreen } from "./components/IngestScreen";
import { Spinner } from "./components/ui";
import { DashboardTab } from "./tabs/Dashboard";
import { PhotosTab } from "./tabs/Photos";
import { MailTab } from "./tabs/Mail";
import { ContactsTab } from "./tabs/Contacts";
import { CalendarTab } from "./tabs/Calendar";
import { KeepTab } from "./tabs/Keep";
import { PlacesTab } from "./tabs/Places";
import { HistoriesTab } from "./tabs/Histories";
import { ExportTab } from "./tabs/Export";

const TABS = [
  { key: "dashboard", label: "Dashboard", icon: IconDashboard },
  { key: "photos", label: "Photos", icon: IconPhotos },
  { key: "mail", label: "Mail", icon: IconMail },
  { key: "contacts", label: "Contacts", icon: IconContacts },
  { key: "calendar", label: "Calendar", icon: IconCalendar },
  { key: "keep", label: "Keep", icon: IconKeep },
  { key: "places", label: "Places", icon: IconLocation },
  { key: "histories", label: "Histories", icon: IconHistories },
  { key: "export", label: "Export", icon: IconExport },
] as const;

type TabKey = (typeof TABS)[number]["key"];

export default function App() {
  const [state, setState] = useState<AppState | null>(null);
  const [tab, setTab] = useState<TabKey>("dashboard");
  const [error, setError] = useState<string | null>(null);
  const [showAbout, setShowAbout] = useState(false);

  const refresh = useCallback(() => {
    getState().then(setState).catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    refresh();
    const subs = [
      onIngestDone(() => refresh()),
      onIngestError((msg) => {
        setError(msg);
        refresh();
      }),
    ];
    return () => {
      subs.forEach((p) => p.then((un) => un()));
    };
  }, [refresh]);

  // Keyboard navigation: Ctrl+1..8 switches tabs.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && e.key >= "1" && e.key <= "9") {
        const idx = Number(e.key) - 1;
        if (TABS[idx]) setTab(TABS[idx].key);
        e.preventDefault();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  if (state === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={28} />
      </div>
    );
  }

  if (state.phase === "empty") {
    return <EmptyState onStarted={refresh} error={error} clearError={() => setError(null)} />;
  }

  if (state.phase === "ingesting") {
    return <IngestScreen />;
  }

  return (
    <div className="h-full flex">
      {/* Sidebar */}
      <nav className="w-52 shrink-0 flex flex-col bg-parchment-deep/60 border-r border-line/70">
        <button
          className="px-4 pt-5 pb-4 flex items-center gap-2.5 text-left"
          onClick={() => setShowAbout(true)}
          title="About Shmoogl Take-In"
        >
          <div className="w-8 h-8 rounded-xl bg-clay text-white flex items-center justify-center font-bold text-sm shadow-card">
            S
          </div>
          <div className="leading-tight">
            <div className="font-semibold text-[13.5px]">Shmoogl Take-In</div>
            <div className="text-[11px] text-ink-faint">your data, back home</div>
          </div>
        </button>
        <div className="flex-1 px-2.5 space-y-0.5 overflow-y-auto">
          {TABS.map((t) => {
            const Icon = t.icon;
            const active = tab === t.key;
            return (
              <button
                key={t.key}
                onClick={() => setTab(t.key)}
                className={`w-full flex items-center gap-2.5 px-3 py-2 rounded-xl text-[13.5px] transition-colors ${
                  active
                    ? "bg-card text-clay-deep font-medium shadow-card"
                    : "text-ink-soft hover:bg-card/60 hover:text-ink"
                }`}
              >
                <Icon size={17} />
                {t.label}
              </button>
            );
          })}
        </div>
        <div className="p-3 border-t border-line/70">
          <div
            className="flex items-center gap-2 text-[11.5px] text-ink-faint px-1 mb-2"
            title={state.corpus?.sourceDir}
          >
            <IconArchiveBox size={13} className="shrink-0" />
            <span className="truncate">{state.corpus?.sourceDir ?? ""}</span>
          </div>
          <button
            onClick={() => rescan().then(refresh)}
            className="w-full flex items-center justify-center gap-1.5 text-[12px] text-ink-soft hover:text-clay-deep border border-line rounded-lg py-1.5 transition-colors"
            title="Drop the index and rebuild it from the archives"
          >
            <IconRefresh size={13} />
            Re-scan
          </button>
        </div>
      </nav>

      {/* Main area */}
      <main className="flex-1 min-w-0 relative">
        {error && (
          <div className="absolute top-3 right-3 z-50 bg-clay-deep text-white text-sm rounded-xl px-4 py-2.5 shadow-lift max-w-md selectable">
            {error}
            <button className="ml-3 underline" onClick={() => setError(null)}>
              dismiss
            </button>
          </div>
        )}
        <div className="h-full">
          {tab === "dashboard" && <DashboardTab onNavigate={(k) => setTab(k as TabKey)} />}
          {tab === "photos" && <PhotosTab />}
          {tab === "mail" && <MailTab />}
          {tab === "contacts" && <ContactsTab />}
          {tab === "calendar" && <CalendarTab />}
          {tab === "keep" && <KeepTab />}
          {tab === "places" && <PlacesTab />}
          {tab === "histories" && <HistoriesTab />}
          {tab === "export" && <ExportTab />}
        </div>
      </main>
      {showAbout && <AboutModal onClose={() => setShowAbout(false)} />}
    </div>
  );
}
