import { useEffect, useState } from "react";
import { getServices } from "../ipc";
import type { ServiceInfo } from "../types";
import { Card, HealthLine, Spinner, fmtBytes, fmtRange } from "../components/ui";
import {
  IconArchiveBox,
  IconCalendar,
  IconContacts,
  IconFolder,
  IconHistories,
  IconKeep,
  IconLocation,
  IconMail,
  IconPhotos,
} from "../icons";

const KIND_META: Record<
  string,
  { icon: typeof IconPhotos; label: string; tab: string | null; tint: string }
> = {
  photos: { icon: IconPhotos, label: "Photos", tab: "photos", tint: "bg-clay-soft text-clay-deep" },
  mail: { icon: IconMail, label: "Mail", tab: "mail", tint: "bg-sky-soft text-ink-soft" },
  contacts: { icon: IconContacts, label: "Contacts", tab: "contacts", tint: "bg-sage-soft text-sage" },
  calendar: { icon: IconCalendar, label: "Calendar", tab: "calendar", tint: "bg-sky-soft text-ink-soft" },
  keep: { icon: IconKeep, label: "Keep", tab: "keep", tint: "bg-clay-soft text-clay-deep" },
  my_activity: { icon: IconHistories, label: "My Activity", tab: "histories", tint: "bg-parchment-deep text-ink-soft" },
  chrome: { icon: IconHistories, label: "Chrome", tab: "histories", tint: "bg-parchment-deep text-ink-soft" },
  youtube: { icon: IconHistories, label: "YouTube", tab: "histories", tint: "bg-clay-soft text-clay-deep" },
  chat: { icon: IconHistories, label: "Google Chat", tab: "histories", tint: "bg-sage-soft text-sage" },
  voice: { icon: IconHistories, label: "Google Voice", tab: "histories", tint: "bg-sky-soft text-ink-soft" },
  tasks: { icon: IconHistories, label: "Tasks", tab: "histories", tint: "bg-sage-soft text-sage" },
  purchases: { icon: IconHistories, label: "Purchases", tab: "histories", tint: "bg-parchment-deep text-ink-soft" },
  location: { icon: IconLocation, label: "Location History", tab: null, tint: "bg-sky-soft text-ink-soft" },
  drive: { icon: IconFolder, label: "Drive", tab: null, tint: "bg-parchment-deep text-ink-soft" },
  other: { icon: IconArchiveBox, label: "Other", tab: null, tint: "bg-parchment-deep text-ink-faint" },
};

export function DashboardTab(props: { onNavigate: (tab: string) => void }) {
  const [services, setServices] = useState<ServiceInfo[] | null>(null);

  useEffect(() => {
    getServices().then(setServices);
  }, []);

  if (services === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  // Deep-parsed services first, then inventory-level, each by size desc.
  const order = (s: ServiceInfo) => (KIND_META[s.kind]?.tab ? 0 : 1);
  const sorted = [...services].sort(
    (a, b) => order(a) - order(b) || b.totalSize - a.totalSize,
  );

  return (
    <div className="h-full overflow-y-auto">
      <div className="max-w-5xl mx-auto px-8 py-8">
        <h1 className="text-2xl font-semibold tracking-tight mb-1">
          What's in your export
        </h1>
        <p className="text-sm text-ink-soft mb-7">
          Everything found across your archives, at a glance.
        </p>
        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
          {sorted.map((s) => {
            const meta = KIND_META[s.kind] ?? KIND_META.other;
            const Icon = meta.icon;
            const clickable = meta.tab !== null && s.itemCount > 0;
            return (
              <Card
                key={s.id}
                className={`p-5 fade-up ${clickable ? "cursor-pointer hover:shadow-lift transition-shadow" : ""}`}
              >
                <div
                  onClick={() => clickable && props.onNavigate(meta.tab!)}
                  role={clickable ? "button" : undefined}
                >
                  <div className="flex items-center gap-3 mb-3">
                    <div
                      className={`w-9 h-9 rounded-xl flex items-center justify-center ${meta.tint}`}
                    >
                      <Icon size={18} />
                    </div>
                    <div className="min-w-0">
                      <div className="font-semibold text-[15px] truncate">
                        {s.displayName || meta.label}
                      </div>
                      <div className="text-[11.5px] text-ink-faint">
                        {fmtRange(s.dateMin, s.dateMax)}
                      </div>
                    </div>
                  </div>
                  <div className="flex items-baseline gap-3 mb-3">
                    <span className="text-xl font-semibold tabular-nums">
                      {s.itemCount.toLocaleString()}
                    </span>
                    <span className="text-[12px] text-ink-faint">items</span>
                    <span className="ml-auto text-[12px] text-ink-faint tabular-nums">
                      {fmtBytes(s.totalSize)}
                    </span>
                  </div>
                  <div className="space-y-1">
                    {s.health.map((h, i) => (
                      <HealthLine key={i} note={h} />
                    ))}
                  </div>
                </div>
              </Card>
            );
          })}
        </div>
        {sorted.length === 0 && (
          <div className="text-center text-ink-soft py-20">
            No services detected in the archives. Try Re-scan, or check the folder holds
            takeout-*.zip files.
          </div>
        )}
      </div>
    </div>
  );
}
