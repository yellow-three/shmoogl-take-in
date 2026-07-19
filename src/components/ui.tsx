import type { ReactNode } from "react";
import { IconCheck, IconInfo, IconWarn } from "../icons";
import type { HealthNote } from "../types";

export function Card(props: { children: ReactNode; className?: string }) {
  return (
    <div
      className={`bg-card rounded-2xl shadow-card border border-line/60 ${props.className ?? ""}`}
    >
      {props.children}
    </div>
  );
}

export function Spinner(props: { size?: number }) {
  const s = props.size ?? 20;
  return (
    <svg
      width={s}
      height={s}
      viewBox="0 0 24 24"
      fill="none"
      className="animate-spin text-clay"
    >
      <circle cx="12" cy="12" r="9" stroke="currentColor" strokeOpacity="0.2" strokeWidth="2.5" />
      <path d="M21 12a9 9 0 00-9-9" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" />
    </svg>
  );
}

export function HealthLine(props: { note: HealthNote }) {
  const { level, text } = props.note;
  const icon =
    level === "warn" ? (
      <IconWarn size={14} className="text-clay-deep shrink-0 mt-0.5" />
    ) : level === "good" ? (
      <IconCheck size={14} className="text-sage shrink-0 mt-0.5" />
    ) : (
      <IconInfo size={14} className="text-ink-faint shrink-0 mt-0.5" />
    );
  return (
    <div className="flex items-start gap-1.5 text-[12.5px] leading-snug text-ink-soft">
      {icon}
      <span>{text}</span>
    </div>
  );
}

export function EmptyTab(props: {
  icon: ReactNode;
  title: string;
  children?: ReactNode;
}) {
  return (
    <div className="h-full flex items-center justify-center">
      <div className="text-center max-w-md fade-up">
        <div className="mx-auto w-14 h-14 rounded-2xl bg-parchment-deep flex items-center justify-center text-ink-faint mb-4">
          {props.icon}
        </div>
        <h2 className="text-lg font-semibold text-ink mb-1.5">{props.title}</h2>
        <div className="text-sm text-ink-soft leading-relaxed">{props.children}</div>
      </div>
    </div>
  );
}

export function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 ** 2) return `${(n / 1024).toFixed(0)} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(1)} MB`;
  return `${(n / 1024 ** 3).toFixed(2)} GB`;
}

export function fmtDate(ts: number | null | undefined): string {
  if (!ts) return "—";
  return new Date(ts * 1000).toLocaleDateString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}

export function fmtDateTime(ts: number | null | undefined): string {
  if (!ts) return "—";
  return new Date(ts * 1000).toLocaleString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

export function fmtRange(min: number | null, max: number | null): string {
  if (!min || !max) return "—";
  const a = new Date(min * 1000);
  const b = new Date(max * 1000);
  const fa = a.toLocaleDateString(undefined, { year: "numeric", month: "short" });
  const fb = b.toLocaleDateString(undefined, { year: "numeric", month: "short" });
  return fa === fb ? fa : `${fa} – ${fb}`;
}
