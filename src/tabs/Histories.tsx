import { useEffect, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { attachmentUrl, historyCategories, historyPage } from "../ipc";
import type { HistoryCategory, HistoryItem } from "../types";
import { EmptyTab, Spinner, fmtDateTime, fmtRange } from "../components/ui";
import { IconHistories, IconSearch } from "../icons";

const PAGE = 300;

const CATEGORY_LABEL: Record<string, string> = {
  youtube_watch: "YouTube — watched",
  youtube_search: "YouTube — searches",
  youtube_subscriptions: "YouTube — subscriptions",
  chrome: "Chrome history",
  chrome_bookmarks: "Chrome bookmarks",
  chrome_reading_list: "Chrome reading list",
  purchase: "Purchases",
  voice: "Google Voice",
  tasks: "Tasks",
  chat: "Google Chat",
};

function categoryLabel(cat: string): string {
  if (CATEGORY_LABEL[cat]) return CATEGORY_LABEL[cat];
  // "activity:Search" → "Search", "activity:Google Play Store" → "Google Play Store"
  if (cat.startsWith("activity:")) return cat.slice("activity:".length);
  return cat;
}

export function HistoriesTab() {
  const [cats, setCats] = useState<HistoryCategory[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [debounced, setDebounced] = useState("");

  useEffect(() => {
    historyCategories().then((cs) => {
      setCats(cs);
      if (cs.length > 0) setSelected(cs[0].category);
    });
  }, []);

  useEffect(() => {
    const t = setTimeout(() => setDebounced(search), 250);
    return () => clearTimeout(t);
  }, [search]);

  if (cats === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  if (cats.length === 0) {
    return (
      <EmptyTab icon={<IconHistories size={26} />} title="No histories found">
        Nothing here — this export doesn't include My Activity, YouTube, Chrome, Voice,
        Chat, Purchases, or Tasks data.
      </EmptyTab>
    );
  }

  return (
    <div className="h-full flex">
      <div className="w-60 shrink-0 border-r border-line/60 overflow-y-auto py-3 px-2">
        {cats.map((c) => (
          <button
            key={c.category}
            onClick={() => setSelected(c.category)}
            className={`w-full rounded-lg px-3 py-2 text-left transition-colors ${
              selected === c.category
                ? "bg-clay-soft text-clay-deep"
                : "text-ink-soft hover:bg-parchment-deep"
            }`}
          >
            <div className="flex items-baseline justify-between gap-2">
              <span className="text-[13px] font-medium truncate">
                {categoryLabel(c.category)}
              </span>
              <span className="text-[11px] text-ink-faint tabular-nums">
                {c.count.toLocaleString()}
              </span>
            </div>
            <div className="text-[11px] text-ink-faint">{fmtRange(c.dateMin, c.dateMax)}</div>
          </button>
        ))}
      </div>

      <div className="flex-1 min-w-0 flex flex-col">
        <div className="px-5 py-3 border-b border-line/60">
          <div className="relative max-w-md">
            <IconSearch
              size={15}
              className="absolute left-3 top-1/2 -translate-y-1/2 text-ink-faint"
            />
            <input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Filter by text…"
              className="w-full bg-card border border-line rounded-xl pl-9 pr-4 py-2 text-[13px] outline-none focus:border-clay selectable"
            />
          </div>
        </div>
        {selected && <HistoryList key={selected + "|" + debounced} category={selected} search={debounced} />}
      </div>
    </div>
  );
}

function HistoryList(props: { category: string; search: string }) {
  const [total, setTotal] = useState<number | null>(null);
  const [rows, setRows] = useState<Map<number, HistoryItem>>(new Map());
  const pending = useRef(new Set<number>());
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    historyPage(props.category, 0, PAGE, props.search).then((r) => {
      setTotal(r.total);
      setRows(new Map(r.rows.map((row, i) => [i, row])));
    });
  }, [props.category, props.search]);

  const virt = useVirtualizer({
    count: total ?? 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 62,
    overscan: 12,
  });

  const vItems = virt.getVirtualItems();
  useEffect(() => {
    for (const v of vItems) {
      const page = Math.floor(v.index / PAGE);
      if (pending.current.has(page) || rows.has(page * PAGE)) continue;
      pending.current.add(page);
      historyPage(props.category, page * PAGE, PAGE, props.search).then((r) => {
        setRows((m) => {
          const next = new Map(m);
          r.rows.forEach((row, i) => next.set(page * PAGE + i, row));
          return next;
        });
      });
    }
  }, [vItems, props.category, props.search, rows]);

  if (total === null) {
    return (
      <div className="flex-1 flex items-center justify-center">
        <Spinner />
      </div>
    );
  }

  if (total === 0) {
    return (
      <div className="flex-1 flex items-center justify-center text-ink-faint text-sm">
        Nothing matches.
      </div>
    );
  }

  return (
    <div ref={scrollRef} className="flex-1 overflow-y-auto">
      <div
        style={{ height: virt.getTotalSize(), position: "relative" }}
        className="max-w-4xl"
      >
        {vItems.map((v) => {
          const row = rows.get(v.index);
          return (
            <div
              key={v.key}
              data-index={v.index}
              ref={virt.measureElement}
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: "100%",
                transform: `translateY(${v.start}px)`,
              }}
            >
              {row ? <HistoryRow item={row} /> : (
                <div className="px-5 py-3">
                  <div className="h-3.5 w-3/4 shimmer rounded mb-1.5" />
                  <div className="h-3 w-1/3 shimmer rounded" />
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function HistoryRow(props: { item: HistoryItem }) {
  const it = props.item;
  const detail = it.detail ?? {};
  const audioFileId = typeof detail.audioFileId === "number" ? detail.audioFileId : null;

  return (
    <div className="px-5 py-2.5 border-b border-line/40 selectable">
      <div className="text-[13.5px] leading-snug">
        {it.url ? (
          <a
            href={it.url}
            target="_blank"
            rel="noreferrer"
            className="text-ink hover:text-clay-deep hover:underline underline-offset-2"
          >
            {it.title}
          </a>
        ) : (
          it.title
        )}
      </div>
      <div className="flex items-baseline gap-3 text-[11.5px] text-ink-faint mt-0.5">
        {it.ts !== null && <span className="tabular-nums">{fmtDateTime(it.ts)}</span>}
        {it.subtitle && <span className="truncate">{it.subtitle}</span>}
      </div>
      {audioFileId !== null && (
        <audio src={attachmentUrl(audioFileId)} controls preload="none" className="mt-2 h-9 w-full max-w-md" />
      )}
    </div>
  );
}
