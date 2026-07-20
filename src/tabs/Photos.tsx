import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { mediaUrl, photoDetail, photosPage, photosSummary, thumbUrl } from "../ipc";
import type { MediaDetail, MediaItem, PhotosSummary } from "../types";
import { EmptyTab, Spinner, fmtBytes, fmtDateTime } from "../components/ui";
import {
  IconChevronLeft,
  IconChevronRight,
  IconClose,
  IconEdit,
  IconLocation,
  IconPhotos,
  IconPlay,
  IconStar,
} from "../icons";

const THUMB = 176; // px cell
const PAGE = 400;

export function PhotosTab() {
  const [summary, setSummary] = useState<PhotosSummary | null>(null);
  const [items, setItems] = useState<Map<number, MediaItem>>(new Map());
  const [detailId, setDetailId] = useState<number | null>(null);
  const pending = useRef(new Set<number>());
  const scrollRef = useRef<HTMLDivElement>(null);
  const [cols, setCols] = useState(6);
  const [rowPitch, setRowPitch] = useState(THUMB + 8);

  useEffect(() => {
    photosSummary().then(setSummary);
  }, []);

  // Responsive columns. Cells stretch to 1fr, so the true row height is the
  // stretched cell width + gap — the virtualizer must use that, not THUMB.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const obs = new ResizeObserver(() => {
      const width = el.clientWidth;
      const c = Math.max(2, Math.floor((width - 24) / (THUMB + 8)));
      setCols(c);
      const cellW = (width - 24 - 8 - (c - 1) * 8) / c; // padding + grid gaps
      setRowPitch(Math.max(THUMB, cellW) + 8);
    });
    obs.observe(el);
    return () => obs.disconnect();
  }, [summary]);

  const total = summary?.total ?? 0;

  // Google-Photos-style layout: a sticky-feeling month header row, then that
  // month's photo rows; months never share a grid row.
  type LayoutRow =
    | { type: "header"; label: string; year: string }
    | { type: "row"; start: number; n: number };
  const HEADER_H = 52;
  const { layout, yearRows } = useMemo(() => {
    const rows: LayoutRow[] = [];
    const yearRows = new Map<string, number>();
    if (!summary) return { layout: rows, yearRows };
    let covered = 0;
    for (const m of summary.months) {
      const year = m.ym.slice(0, 4);
      if (!yearRows.has(year)) yearRows.set(year, rows.length);
      rows.push({ type: "header", label: fmtMonthLabel(m.ym), year });
      for (let i = 0; i < m.count; i += cols) {
        rows.push({ type: "row", start: m.startIndex + i, n: Math.min(cols, m.count - i) });
      }
      covered = m.startIndex + m.count;
    }
    if (covered < summary.total) {
      if (covered > 0) rows.push({ type: "header", label: "Undated", year: "" });
      for (let i = covered; i < summary.total; i += cols) {
        rows.push({ type: "row", start: i, n: Math.min(cols, summary.total - i) });
      }
    }
    return { layout: rows, yearRows };
  }, [summary, cols]);

  const virt = useVirtualizer({
    count: layout.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => (layout[i]?.type === "header" ? HEADER_H : rowPitch),
    overscan: 8,
  });

  useEffect(() => {
    virt.measure();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rowPitch, cols, layout]);

  const ensureLoaded = useCallback(
    (index: number) => {
      const page = Math.floor(index / PAGE);
      if (pending.current.has(page)) return;
      const start = page * PAGE;
      if (items.has(start)) return;
      pending.current.add(page);
      photosPage(start, PAGE).then((rows) => {
        setItems((m) => {
          const next = new Map(m);
          rows.forEach((r, i) => next.set(start + i, r));
          return next;
        });
      });
    },
    [items],
  );

  const vRows = virt.getVirtualItems();
  useEffect(() => {
    if (!total) return;
    for (const row of vRows) {
      const lr = layout[row.index];
      if (!lr || lr.type !== "row") continue;
      ensureLoaded(lr.start);
      ensureLoaded(Math.min(lr.start + lr.n - 1, total - 1));
    }
  }, [vRows, layout, total, ensureLoaded]);

  if (summary === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  if (total === 0) {
    return (
      <EmptyTab icon={<IconPhotos size={26} />} title="No photos found">
        This export doesn't contain a Google Photos folder — or it hasn't been indexed
        yet.
      </EmptyTab>
    );
  }

  const years = [...yearRows.keys()];

  return (
    <div className="h-full flex">
      <div ref={scrollRef} className="flex-1 overflow-y-auto px-3 py-3">
        <div
          style={{ height: virt.getTotalSize(), width: "100%", position: "relative" }}
        >
          {vRows.map((row) => {
            const lr = layout[row.index];
            if (!lr) return null;
            const base: React.CSSProperties = {
              position: "absolute",
              top: 0,
              left: 0,
              width: "100%",
              transform: `translateY(${row.start}px)`,
            };
            if (lr.type === "header") {
              return (
                <div
                  key={row.key}
                  style={{ ...base, height: HEADER_H }}
                  className="flex items-end pb-2 px-1.5"
                >
                  <span className="text-[15px] font-semibold">{lr.label}</span>
                </div>
              );
            }
            return (
              <div
                key={row.key}
                style={{
                  ...base,
                  display: "grid",
                  gridTemplateColumns: `repeat(${cols}, 1fr)`,
                  gap: 8,
                  padding: "0 4px",
                }}
              >
                {Array.from({ length: cols }, (_, c) => {
                  if (c >= lr.n) return <div key={c} />;
                  const idx = lr.start + c;
                  const item = items.get(idx);
                  return (
                    <Cell key={c} item={item} onOpen={(id) => setDetailId(id)} />
                  );
                })}
              </div>
            );
          })}
        </div>
      </div>

      {/* Timeline scrubber */}
      {years.length > 1 && (
        <div className="w-14 shrink-0 border-l border-line/60 py-4 flex flex-col items-center gap-1 overflow-y-auto">
          {years.map((y) => (
            <button
              key={y}
              className="text-[11px] text-ink-faint hover:text-clay-deep py-1 tabular-nums"
              onClick={() => {
                const r = yearRows.get(y);
                if (r !== undefined) virt.scrollToIndex(r, { align: "start" });
              }}
            >
              {y}
            </button>
          ))}
        </div>
      )}

      {detailId !== null && (
        <DetailView
          id={detailId}
          total={total}
          items={items}
          ensureLoaded={ensureLoaded}
          onClose={() => setDetailId(null)}
          onNav={(id) => setDetailId(id)}
        />
      )}
    </div>
  );
}

function Cell(props: { item: MediaItem | undefined; onOpen: (id: number) => void }) {
  const { item } = props;
  if (!item) {
    return <div className="aspect-square rounded-lg shimmer" />;
  }
  return (
    <button
      className="relative aspect-square rounded-lg overflow-hidden bg-parchment-deep group focus:outline-none focus:ring-2 focus:ring-clay"
      onClick={() => props.onOpen(item.id)}
      title={item.fileName}
    >
      <img
        src={thumbUrl(item.id)}
        loading="lazy"
        className="w-full h-full object-cover group-hover:scale-[1.03] transition-transform duration-200"
        alt={item.fileName}
      />
      {item.isVideo && (
        <span className="absolute top-1.5 right-1.5 bg-black/50 rounded-full p-1 text-white">
          <IconPlay size={11} />
        </span>
      )}
      {item.isEdited && (
        <span className="absolute bottom-1.5 left-1.5 bg-black/45 rounded-full p-1 text-white">
          <IconEdit size={10} />
        </span>
      )}
    </button>
  );
}

function DetailView(props: {
  id: number;
  total: number;
  items: Map<number, MediaItem>;
  ensureLoaded: (index: number) => void;
  onClose: () => void;
  onNav: (id: number) => void;
}) {
  const [detail, setDetail] = useState<MediaDetail | null>(null);
  const [showOriginal, setShowOriginal] = useState(false);
  const pendingNav = useRef<number | null>(null);

  useEffect(() => {
    setDetail(null);
    setShowOriginal(false);
    photoDetail(props.id).then(setDetail);
  }, [props.id]);

  // Index of current item for prev/next navigation.
  const idxEntry = [...props.items.entries()].find(([, v]) => v.id === props.id);
  const idx = idxEntry?.[0];

  const nav = useCallback(
    (delta: number) => {
      if (idx === undefined) return;
      const target = idx + delta;
      if (target < 0 || target >= props.total) return;
      const next = props.items.get(target);
      if (next) {
        props.onNav(next.id);
      } else {
        // Neighbor page not loaded yet — fetch it and hop once it arrives.
        pendingNav.current = target;
        props.ensureLoaded(target);
      }
    },
    [idx, props],
  );

  // Complete a navigation that was waiting on a page load.
  useEffect(() => {
    if (pendingNav.current !== null) {
      const item = props.items.get(pendingNav.current);
      if (item) {
        pendingNav.current = null;
        props.onNav(item.id);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.items]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") props.onClose();
      if (e.key === "ArrowLeft") nav(-1);
      if (e.key === "ArrowRight") nav(1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [nav, props]);

  const viewId =
    showOriginal && detail?.originalId != null ? detail.originalId : props.id;

  return (
    <div className="fixed inset-0 z-40 bg-ink/90 flex">
      <div className="flex-1 relative flex items-center justify-center min-w-0">
        <button
          className="absolute top-4 left-4 text-white/70 hover:text-white z-10"
          onClick={props.onClose}
        >
          <IconClose size={24} />
        </button>
        <button
          className="absolute left-3 top-1/2 -translate-y-1/2 text-white/50 hover:text-white z-10 p-2"
          onClick={() => nav(-1)}
        >
          <IconChevronLeft size={30} />
        </button>
        <button
          className="absolute right-3 top-1/2 -translate-y-1/2 text-white/50 hover:text-white z-10 p-2"
          onClick={() => nav(1)}
        >
          <IconChevronRight size={30} />
        </button>
        {detail?.isVideo ? (
          <video
            key={viewId}
            src={mediaUrl(viewId)}
            controls
            autoPlay
            className="max-h-full max-w-full"
          />
        ) : (
          <img
            key={viewId}
            src={mediaUrl(viewId)}
            className="max-h-full max-w-full object-contain"
            alt={detail?.fileName ?? ""}
          />
        )}
      </div>

      <aside className="w-80 shrink-0 bg-card h-full overflow-y-auto p-5 selectable">
        {detail === null ? (
          <div className="flex justify-center pt-10">
            <Spinner />
          </div>
        ) : (
          <div className="space-y-4 text-[13px]">
            <div>
              <div className="font-semibold text-[15px] break-all mb-1 flex items-center gap-2">
                {detail.fileName}
                {detail.favorited && <IconStar size={14} className="text-clay shrink-0" />}
              </div>
              <div className="text-ink-faint text-[12px]">
                {fmtBytes(detail.sizeBytes)} · {detail.width ?? "?"}×{detail.height ?? "?"}
              </div>
            </div>

            <Field label="Taken">
              {fmtDateTime(detail.takenAt)}
              <span className="ml-2 inline-block text-[10.5px] uppercase tracking-wide bg-parchment-deep text-ink-faint rounded px-1.5 py-0.5">
                {provenanceLabel(detail.takenSrc)}
              </span>
            </Field>

            {detail.description && <Field label="Description">{detail.description}</Field>}

            {detail.lat !== null && detail.lon !== null && (
              <Field label="Location">
                <span className="inline-flex items-center gap-1.5">
                  <IconLocation size={13} className="text-ink-faint" />
                  {detail.lat.toFixed(5)}, {detail.lon.toFixed(5)}
                </span>
              </Field>
            )}

            {detail.albums.length > 0 && (
              <Field label="Albums">
                <div className="flex flex-wrap gap-1.5">
                  {detail.albums.map((a) => (
                    <span
                      key={a}
                      className="bg-sage-soft text-sage rounded-full px-2.5 py-0.5 text-[12px]"
                    >
                      {a}
                    </span>
                  ))}
                </div>
              </Field>
            )}

            {(detail.originalId !== null || detail.editedId !== null) && (
              <Field label="Versions">
                <button
                  className="text-clay-deep underline underline-offset-2"
                  onClick={() => setShowOriginal((v) => !v)}
                >
                  {detail.originalId !== null
                    ? showOriginal
                      ? "Show edited version"
                      : "Show original version"
                    : "This is the original — an edited copy exists"}
                </button>
              </Field>
            )}

            <Field label="Source">
              <div className="text-[12px] text-ink-faint break-all">
                {detail.archivePath.split(/[\\/]/).pop()} → {detail.entryPath}
              </div>
              {detail.sidecarPath && (
                <div className="text-[12px] text-ink-faint break-all mt-1">
                  sidecar: {detail.sidecarPath.split("/").pop()}
                </div>
              )}
            </Field>
          </div>
        )}
      </aside>
    </div>
  );
}

function Field(props: { label: string; children: React.ReactNode }) {
  return (
    <div>
      <div className="text-[11px] uppercase tracking-wider text-ink-faint mb-1">
        {props.label}
      </div>
      <div>{props.children}</div>
    </div>
  );
}

const MONTH_NAMES = [
  "January", "February", "March", "April", "May", "June",
  "July", "August", "September", "October", "November", "December",
];

/** "2024-07" → "July 2024" */
function fmtMonthLabel(ym: string): string {
  const m = Number(ym.slice(5, 7));
  return `${MONTH_NAMES[m - 1] ?? ym} ${ym.slice(0, 4)}`;
}

function provenanceLabel(src: string): string {
  switch (src) {
    case "sidecar":
      return "from metadata";
    case "exif":
      return "from EXIF";
    case "filename":
      return "from filename";
    case "mtime":
      return "file date";
    default:
      return src;
  }
}
