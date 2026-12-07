// Pure logic for the Timeline screen: window maths, bar positions, axis ticks, idle/stuck flags,
// filtering, sorting and grouping. Kept free of React so it can be unit tested.
import type { MrEventKind } from "@/bindings/MrEventKind";
import type { MrStage } from "@/bindings/MrStage";
import type { TimelineMark } from "@/bindings/TimelineMark";
import type { TimelineRow } from "@/bindings/TimelineRow";

export const DAY_MS = 86_400_000;

export type TimelineWindow = "7" | "14" | "30";
export const WINDOW_OPTIONS: { value: TimelineWindow; label: string }[] = [
  { value: "7", label: "7d" },
  { value: "14", label: "14d" },
  { value: "30", label: "30d" },
];
export const DEFAULT_WINDOW: TimelineWindow = "14";

export type TimelineGroupBy = "mr" | "person" | "project";
export const GROUP_OPTIONS: { value: TimelineGroupBy; label: string }[] = [
  { value: "mr", label: "By MR" },
  { value: "person", label: "By person" },
  { value: "project", label: "By project" },
];

/** Stages shown in the legend, in life order. */
export const LEGEND_STAGES: MrStage[] = ["draft", "needs_review", "changes_requested", "approved", "ready"];

/** Window start in ms for a window of `days` ending at `now`. */
export function windowStart(now: number, days: number): number {
  return now - Math.max(1, days) * DAY_MS;
}

/** Position of `iso` along the window as a percentage, clamped to 0..100 (null when unparseable). */
export function pctAt(iso: string | null | undefined, start: number, now: number): number | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return null;
  const span = now - start;
  if (span <= 0) return 100;
  return Math.min(100, Math.max(0, ((t - start) / span) * 100));
}

export type Box = { left: number; width: number };

/** Left offset and width (both %) of a span inside the window; null when it falls outside it. */
export function spanBox(from: string, to: string, start: number, now: number): Box | null {
  const a = pctAt(from, start, now);
  const b = pctAt(to, start, now);
  if (a == null || b == null) return null;
  const left = Math.min(a, b);
  const width = Math.abs(b - a);
  if (width <= 0) return null;
  return { left, width };
}

/** Where the merged ✓ goes, or null for open/closed rows or an end outside the window. */
export function mergedPct(row: Pick<TimelineRow, "state" | "ended_at">, start: number, now: number): number | null {
  if (row.state !== "merged" || !row.ended_at) return null;
  const t = Date.parse(row.ended_at);
  if (Number.isNaN(t) || t < start) return null;
  return pctAt(row.ended_at, start, now);
}

/** Leftmost position of the row's bars (where the partial dashed edge is drawn). */
export function rowStartPct(row: Pick<TimelineRow, "segments">, start: number, now: number): number | null {
  let min: number | null = null;
  for (const s of row.segments) {
    const p = pctAt(s.from, start, now);
    if (p != null && (min == null || p < min)) min = p;
  }
  return min;
}

export type AxisTick = { pct: number; label: string };

/** Day step between labelled ticks for a window. */
export function tickStep(days: number): number {
  if (days <= 7) return 1;
  if (days <= 14) return 2;
  return 5;
}

/** Axis labels from -Nd to "now", left to right. */
export function axisTicks(days: number): AxisTick[] {
  const d = Math.max(1, days);
  const step = tickStep(d);
  const out: AxisTick[] = [];
  for (let back = d; back > 0; back -= step) out.push({ pct: ((d - back) / d) * 100, label: `-${back}d` });
  out.push({ pct: 100, label: "now" });
  return out;
}

export type RowFlags = { idle: number | null; stuck: { stage: MrStage; days: number } | null };

/** Idle / stuck flags for open MRs (thresholds from settings; strictly greater than). */
export function rowFlags(
  row: Pick<TimelineRow, "state" | "ended_at" | "idle_days" | "stage_days" | "stage">,
  idleDays: number,
  stuckDays: number,
): RowFlags {
  if (row.state !== "opened" || row.ended_at) return { idle: null, stuck: null };
  return {
    idle: row.idle_days > idleDays ? Math.floor(row.idle_days) : null,
    stuck: row.stage_days > stuckDays ? { stage: row.stage, days: Math.floor(row.stage_days) } : null,
  };
}

/** "3.4" → "3d", sub-day → "<1d". */
export function daysShort(d: number): string {
  if (!Number.isFinite(d) || d < 1) return "<1d";
  return `${Math.floor(d)}d`;
}

const KIND_LABELS: Partial<Record<MrEventKind, string>> = {
  pushed: "Push",
  commented: "Comment",
  approved: "Approval",
  unapproved: "Approval removed",
  changes_requested: "Changes requested",
  reviewed: "Review",
  review_requested: "Review requested",
};

export function markKindLabel(k: MrEventKind): string {
  return KIND_LABELS[k] ?? k.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());
}

/** Tooltip for a tick: "Push · ravi · 3 Dec, 14:05". */
export function markTitle(m: TimelineMark, locale?: string): string {
  const t = Date.parse(m.at);
  const when = Number.isNaN(t)
    ? m.at
    : new Date(t).toLocaleString(locale, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  return [markKindLabel(m.kind), m.actor || "someone", when].join(" · ");
}

/** Text filter over title, !iid, author and project. */
export function matchesTimeline(row: Pick<TimelineRow, "iid" | "title" | "author" | "project_name">, q: string): boolean {
  const s = q.trim().toLowerCase();
  if (!s) return true;
  return [`!${row.iid}`, row.title, row.author, row.project_name].some((v) => v.toLowerCase().includes(s));
}

const isOpen = (r: Pick<TimelineRow, "state" | "ended_at">) => r.state === "opened" && !r.ended_at;

/** Open first, then newest created first; stable on ties by mr_id desc. */
export function sortTimeline<T extends Pick<TimelineRow, "state" | "ended_at" | "created_at" | "mr_id">>(rows: T[]): T[] {
  return [...rows].sort((a, b) => {
    const o = Number(isOpen(b)) - Number(isOpen(a));
    if (o) return o;
    const ta = Date.parse(a.created_at) || 0;
    const tb = Date.parse(b.created_at) || 0;
    return tb - ta || b.mr_id - a.mr_id;
  });
}

export type TimelineGroup<T> = { key: string; label: string | null; rows: T[] };

/**
 * Groups already-sorted rows. "mr" yields one unlabelled group. Person/project groups are
 * ordered by open MR count desc, then size desc, then name; rows keep their incoming order.
 */
export function groupTimeline<T extends Pick<TimelineRow, "author" | "project_name" | "project_id" | "state" | "ended_at">>(
  rows: T[],
  by: TimelineGroupBy,
): TimelineGroup<T>[] {
  if (by === "mr") return rows.length ? [{ key: "all", label: null, rows }] : [];
  const map = new Map<string, TimelineGroup<T>>();
  for (const r of rows) {
    const key = by === "person" ? r.author.toLowerCase() : String(r.project_id);
    const label = by === "person" ? r.author : r.project_name;
    let g = map.get(key);
    if (!g) {
      g = { key, label, rows: [] };
      map.set(key, g);
    }
    g.rows.push(r);
  }
  const open = (g: TimelineGroup<T>) => g.rows.filter(isOpen).length;
  return [...map.values()].sort(
    (a, b) => open(b) - open(a) || b.rows.length - a.rows.length || (a.label ?? "").localeCompare(b.label ?? ""),
  );
}
