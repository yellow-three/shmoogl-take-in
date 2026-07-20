import { useEffect, useMemo, useRef, useState } from "react";
import { attachmentUrl, keepNotes } from "../ipc";
import type { KeepNote } from "../types";
import { EmptyTab, Spinner, fmtDate } from "../components/ui";
import { IconClose, IconKeep, IconPin } from "../icons";

/** Google Keep color names → warm-adjusted swatches. */
const KEEP_COLORS: Record<string, string> = {
  DEFAULT: "#fffdf9",
  RED: "#fbe4dd",
  ORANGE: "#fdebd2",
  YELLOW: "#fdf3cf",
  GREEN: "#e5f0da",
  TEAL: "#daf0ec",
  BLUE: "#ddeaf5",
  CERULEAN: "#ddeaf5",
  PURPLE: "#eae2f5",
  PINK: "#f8e0ec",
  BROWN: "#ece2d9",
  GRAY: "#e9e9e5",
};

export function KeepTab() {
  // Fetch everything once (archived included); label/archived filtering is
  // client-side so the chip list never collapses and an all-archived corpus
  // still surfaces the "Show archived" control.
  const [allNotes, setAllNotes] = useState<KeepNote[] | null>(null);
  const [label, setLabel] = useState<string | null>(null);
  const [showArchived, setShowArchived] = useState(false);
  const [open, setOpen] = useState<KeepNote | null>(null);

  useEffect(() => {
    keepNotes(null, true).then(setAllNotes);
  }, []);

  const labels = useMemo(() => {
    const s = new Set<string>();
    allNotes?.forEach((n) => n.labels.forEach((l) => s.add(l)));
    return [...s].sort();
  }, [allNotes]);

  if (allNotes === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  if (allNotes.length === 0) {
    return (
      <EmptyTab icon={<IconKeep size={26} />} title="No Keep notes found">
        This export doesn't include a Keep folder.
      </EmptyTab>
    );
  }

  const archivedCount = allNotes.filter((n) => n.archived).length;
  const notes = allNotes
    .filter((n) => showArchived || !n.archived)
    .filter((n) => label === null || n.labels.includes(label));
  const pinned = notes.filter((n) => n.pinned);
  const rest = notes.filter((n) => !n.pinned);

  return (
    <div className="h-full overflow-y-auto">
      <div className="max-w-6xl mx-auto px-8 py-6">
        <div className="flex items-center gap-2 mb-6 flex-wrap">
          <h1 className="text-lg font-semibold mr-3">Keep</h1>
          <Chip active={label === null} onClick={() => setLabel(null)}>
            All
          </Chip>
          {labels.map((l) => (
            <Chip key={l} active={label === l} onClick={() => setLabel(l)}>
              {l}
            </Chip>
          ))}
          <div className="flex-1" />
          <Chip active={showArchived} onClick={() => setShowArchived((v) => !v)}>
            {showArchived ? "Hide archived" : `Show archived (${archivedCount})`}
          </Chip>
        </div>

        {notes.length === 0 && (
          <div className="text-center text-ink-soft text-sm py-16">
            {archivedCount > 0 && !showArchived
              ? "All matching notes are archived — use the toggle above."
              : "Nothing matches this filter."}
          </div>
        )}

        {pinned.length > 0 && (
          <>
            <SectionLabel>Pinned</SectionLabel>
            <Masonry notes={pinned} onOpen={setOpen} />
          </>
        )}
        {rest.length > 0 && (
          <>
            {pinned.length > 0 && <SectionLabel>Others</SectionLabel>}
            <Masonry notes={rest} onOpen={setOpen} />
          </>
        )}
      </div>

      {open && <NoteModal note={open} onClose={() => setOpen(null)} />}
    </div>
  );
}

function Chip(props: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={props.onClick}
      className={`px-3 py-1 rounded-full text-[12px] transition-colors ${
        props.active
          ? "bg-clay text-white"
          : "bg-parchment-deep text-ink-soft hover:text-ink"
      }`}
    >
      {props.children}
    </button>
  );
}

function SectionLabel(props: { children: React.ReactNode }) {
  return (
    <div className="text-[11px] uppercase tracking-wider text-ink-faint mb-3 mt-2">
      {props.children}
    </div>
  );
}

/** Masonry that distributes notes row-major (left→right, then down), so the
 *  date order stays readable — CSS `columns` fills column-by-column, which
 *  scattered dates vertically. */
function Masonry(props: { notes: KeepNote[]; onOpen: (n: KeepNote) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [cols, setCols] = useState(3);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const obs = new ResizeObserver(() => {
      setCols(Math.max(2, Math.min(4, Math.floor(el.clientWidth / 280))));
    });
    obs.observe(el);
    return () => obs.disconnect();
  }, []);
  const columns = useMemo(() => {
    const out: KeepNote[][] = Array.from({ length: cols }, () => []);
    props.notes.forEach((n, i) => out[i % cols].push(n));
    return out;
  }, [props.notes, cols]);
  return (
    <div
      ref={ref}
      className="grid gap-4 mb-6"
      style={{ gridTemplateColumns: `repeat(${cols}, 1fr)` }}
    >
      {columns.map((col, i) => (
        <div key={i} className="flex flex-col gap-0 min-w-0">
          {col.map((n) => (
            <NoteCard key={n.id} note={n} onOpen={() => props.onOpen(n)} />
          ))}
        </div>
      ))}
    </div>
  );
}

function NoteCard(props: { note: KeepNote; onOpen: () => void }) {
  const n = props.note;
  const bg = KEEP_COLORS[n.color] ?? KEEP_COLORS.DEFAULT;
  return (
    <div
      className="break-inside-avoid mb-4 rounded-2xl border border-line/70 shadow-card p-4 cursor-pointer hover:shadow-lift transition-shadow"
      style={{ background: bg }}
      onClick={props.onOpen}
    >
      <div className="flex items-start justify-between gap-2 mb-1.5">
        {n.title && <div className="font-semibold text-[14px] leading-snug">{n.title}</div>}
        {n.pinned && <IconPin size={13} className="text-ink-faint shrink-0 mt-0.5" />}
      </div>
      {n.listItems ? (
        <div className="space-y-1">
          {n.listItems.slice(0, 12).map((it, i) => (
            <div key={i} className="flex items-start gap-2 text-[12.5px] leading-snug">
              <span
                className={`mt-0.5 w-3.5 h-3.5 shrink-0 rounded border text-[9px] flex items-center justify-center ${
                  it.checked
                    ? "bg-sage border-sage text-white"
                    : "border-ink-faint/50"
                }`}
              >
                {it.checked ? "✓" : ""}
              </span>
              <span className={it.checked ? "line-through text-ink-faint" : ""}>
                {it.text}
              </span>
            </div>
          ))}
          {n.listItems.length > 12 && (
            <div className="text-[11.5px] text-ink-faint">
              +{n.listItems.length - 12} more…
            </div>
          )}
        </div>
      ) : (
        <div className="text-[12.5px] leading-relaxed whitespace-pre-wrap line-clamp-[14]">
          {n.textContent}
        </div>
      )}
      {n.attachments.length > 0 && (
        <div className="mt-3 grid grid-cols-2 gap-1.5">
          {n.attachments
            .filter((a) => a.mime.startsWith("image/"))
            .slice(0, 4)
            .map((a) => (
              <img
                key={a.fileId}
                src={attachmentUrl(a.fileId)}
                className="rounded-lg w-full object-cover max-h-28"
                loading="lazy"
                alt=""
              />
            ))}
        </div>
      )}
      <div className="mt-2.5 flex items-center gap-1.5 flex-wrap">
        {n.labels.map((l) => (
          <span
            key={l}
            className="text-[10.5px] bg-black/5 rounded-full px-2 py-0.5 text-ink-soft"
          >
            {l}
          </span>
        ))}
        {n.archived && (
          <span className="text-[10.5px] bg-black/5 rounded-full px-2 py-0.5 text-ink-faint">
            archived
          </span>
        )}
        <span className="ml-auto text-[10.5px] text-ink-faint">{fmtDate(n.editedAt)}</span>
      </div>
    </div>
  );
}

function NoteModal(props: { note: KeepNote; onClose: () => void }) {
  const n = props.note;
  const bg = KEEP_COLORS[n.color] ?? KEEP_COLORS.DEFAULT;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && props.onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [props]);

  return (
    <div
      className="fixed inset-0 z-40 bg-ink/60 flex items-center justify-center p-8"
      onClick={props.onClose}
    >
      <div
        className="max-w-2xl w-full max-h-[85vh] overflow-y-auto rounded-2xl shadow-lift p-6 selectable"
        style={{ background: bg }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-3 mb-3">
          <h2 className="text-lg font-semibold leading-snug">{n.title || "(untitled)"}</h2>
          <button onClick={props.onClose} className="text-ink-faint hover:text-ink">
            <IconClose size={18} />
          </button>
        </div>
        {n.listItems ? (
          <div className="space-y-1.5">
            {n.listItems.map((it, i) => (
              <div key={i} className="flex items-start gap-2.5 text-[14px] leading-snug">
                <span
                  className={`mt-0.5 w-4 h-4 shrink-0 rounded border text-[10px] flex items-center justify-center ${
                    it.checked ? "bg-sage border-sage text-white" : "border-ink-faint/50"
                  }`}
                >
                  {it.checked ? "✓" : ""}
                </span>
                <span className={it.checked ? "line-through text-ink-faint" : ""}>
                  {it.text}
                </span>
              </div>
            ))}
          </div>
        ) : (
          <div className="text-[14px] leading-relaxed whitespace-pre-wrap">
            {n.textContent}
          </div>
        )}
        {n.attachments.length > 0 && (
          <div className="mt-4 space-y-3">
            {n.attachments.map((a) =>
              a.mime.startsWith("image/") ? (
                <img
                  key={a.fileId}
                  src={attachmentUrl(a.fileId)}
                  className="rounded-xl max-w-full"
                  alt=""
                />
              ) : a.mime.startsWith("audio/") ? (
                <audio key={a.fileId} src={attachmentUrl(a.fileId)} controls className="w-full" />
              ) : (
                <div key={a.fileId} className="text-[12.5px] text-ink-soft">
                  {a.name}
                </div>
              ),
            )}
          </div>
        )}
        <div className="mt-4 text-[11.5px] text-ink-faint">
          edited {fmtDate(n.editedAt)}
        </div>
      </div>
    </div>
  );
}
