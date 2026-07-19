import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { calendarsList, eventsPage } from "../ipc";
import type { CalendarInfo, EventRow } from "../types";
import { EmptyTab, Spinner } from "../components/ui";
import { IconCalendar } from "../icons";

const PAGE = 300;

export function CalendarTab() {
  const [calendars, setCalendars] = useState<CalendarInfo[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);

  useEffect(() => {
    calendarsList().then((cs) => {
      setCalendars(cs);
      if (cs.length > 0) setSelected(cs[0].name);
    });
  }, []);

  if (calendars === null) {
    return (
      <div className="h-full flex items-center justify-center">
        <Spinner size={26} />
      </div>
    );
  }

  if (calendars.length === 0) {
    return (
      <EmptyTab icon={<IconCalendar size={26} />} title="No calendars found">
        This export doesn't include a Calendar folder with .ics files.
      </EmptyTab>
    );
  }

  return (
    <div className="h-full flex flex-col">
      <div className="px-6 pt-5 pb-3 flex items-center gap-2 border-b border-line/60">
        <h1 className="text-lg font-semibold mr-3">Calendar</h1>
        {calendars.map((c) => (
          <button
            key={c.name}
            onClick={() => setSelected(c.name)}
            className={`px-3 py-1.5 rounded-full text-[12.5px] transition-colors ${
              selected === c.name
                ? "bg-clay text-white"
                : "bg-parchment-deep text-ink-soft hover:text-ink"
            }`}
          >
            {c.name} · {c.count.toLocaleString()}
          </button>
        ))}
      </div>
      {selected && <Agenda key={selected} calendarName={selected} />}
    </div>
  );
}

function Agenda(props: { calendarName: string }) {
  const [total, setTotal] = useState<number | null>(null);
  const [rows, setRows] = useState<Map<number, EventRow>>(new Map());
  const pending = useRef(new Set<number>());
  const scrollRef = useRef<HTMLDivElement>(null);
  const landAt = useRef<number | null>(null);

  useEffect(() => {
    eventsPage(props.calendarName, 0, PAGE).then((r) => {
      setTotal(r.total);
      setRows(new Map(r.rows.map((row, i) => [i, row])));
      // Land the scroll on "today" — future recurring instances sort first.
      landAt.current = r.futureCount > 0 && r.futureCount < r.total ? r.futureCount : null;
    });
  }, [props.calendarName]);

  const virt = useVirtualizer({
    count: total ?? 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 56,
    overscan: 15,
  });

  useEffect(() => {
    if (total !== null && landAt.current !== null) {
      virt.scrollToIndex(landAt.current, { align: "start" });
      landAt.current = null;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [total]);

  const vItems = virt.getVirtualItems();
  useEffect(() => {
    for (const v of vItems) {
      const page = Math.floor(v.index / PAGE);
      if (pending.current.has(page) || rows.has(page * PAGE)) continue;
      pending.current.add(page);
      eventsPage(props.calendarName, page * PAGE, PAGE).then((r) => {
        setRows((m) => {
          const next = new Map(m);
          r.rows.forEach((row, i) => next.set(page * PAGE + i, row));
          return next;
        });
      });
    }
  }, [vItems, props.calendarName, rows]);

  // Month headers: computed from loaded rows (first event of each month gets one).
  const monthOf = useMemo(() => {
    return (row: EventRow) =>
      new Date(row.start * 1000).toLocaleDateString(undefined, {
        year: "numeric",
        month: "long",
      });
  }, []);

  if (total === null) {
    return (
      <div className="flex-1 flex items-center justify-center">
        <Spinner />
      </div>
    );
  }

  return (
    <div ref={scrollRef} className="flex-1 overflow-y-auto">
      <div
        style={{ height: virt.getTotalSize(), position: "relative" }}
        className="max-w-3xl mx-auto"
      >
        {vItems.map((v) => {
          const row = rows.get(v.index);
          const prev = v.index > 0 ? rows.get(v.index - 1) : undefined;
          const showMonth =
            row && (v.index === 0 || (prev && monthOf(prev) !== monthOf(row)));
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
              {row ? (
                <div className="px-6">
                  {showMonth && (
                    <div className="text-[13px] font-semibold text-clay-deep pt-5 pb-2">
                      {monthOf(row)}
                    </div>
                  )}
                  <div className="flex gap-4 py-2 border-b border-line/40">
                    <div className="w-24 shrink-0 text-right">
                      <div className="text-[13px] font-medium tabular-nums">
                        {new Date(row.start * 1000).toLocaleDateString(undefined, {
                          day: "numeric",
                          month: "short",
                        })}
                      </div>
                      <div className="text-[11.5px] text-ink-faint tabular-nums">
                        {row.allDay
                          ? "all day"
                          : new Date(row.start * 1000).toLocaleTimeString(undefined, {
                              hour: "numeric",
                              minute: "2-digit",
                            })}
                      </div>
                    </div>
                    <div className="min-w-0 selectable">
                      <div className="text-[13.5px] font-medium leading-snug">
                        {row.summary || "(untitled event)"}
                        {row.isRecurringInstance && (
                          <span className="ml-2 text-[10.5px] uppercase tracking-wide bg-parchment-deep text-ink-faint rounded px-1.5 py-0.5">
                            recurring
                          </span>
                        )}
                      </div>
                      {row.location && (
                        <div className="text-[12px] text-ink-faint truncate">
                          {row.location}
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              ) : (
                <div className="px-6 py-3">
                  <div className="h-4 w-2/3 shimmer rounded" />
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
