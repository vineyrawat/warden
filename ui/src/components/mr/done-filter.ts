// "Show merged / closed?" filter shared by the Board and Timeline. Both start on open MRs only;
// finished ones show only when asked for, and only as far back as asked.

export type DoneWindow = "open" | "1" | "7" | "30";

export const DEFAULT_DONE: DoneWindow = "open";

export const DONE_OPTIONS: { value: DoneWindow; label: string }[] = [
  { value: "open", label: "Open" },
  { value: "1", label: "+ closed since yesterday" },
  { value: "7", label: "+ 7 days" },
  { value: "30", label: "+ 30 days" },
];

const DAY = 86_400_000;

/** Earliest finish time still shown (`null` = finished MRs are hidden). "1" means since the start of yesterday, local time. */
export function doneSince(w: DoneWindow, now: number = Date.now()): number | null {
  if (w === "open") return null;
  if (w === "1") {
    const d = new Date(now);
    d.setHours(0, 0, 0, 0);
    return d.getTime() - DAY;
  }
  return now - Number(w) * DAY;
}

type Finished = { state: string; merged_at?: string | null; closed_at?: string | null; ended_at?: string | null };

function endedAt(r: Finished): string | null {
  return r.ended_at ?? r.merged_at ?? r.closed_at ?? null;
}

export function isFinished(r: Finished): boolean {
  return r.state === "merged" || r.state === "closed" || !!r.ended_at;
}

/** Open MRs always pass; merged / closed ones only when they finished inside the window. */
export function passesDone(r: Finished, w: DoneWindow, now: number = Date.now()): boolean {
  if (!isFinished(r)) return true;
  const since = doneSince(w, now);
  if (since == null) return false;
  const t = Date.parse(endedAt(r) ?? "");
  return Number.isFinite(t) && t >= since;
}

/** "since yesterday" / "in the last 7 days" ("" for open only). */
export function doneSpan(w: DoneWindow): string {
  if (w === "open") return "";
  return w === "1" ? "since yesterday" : `in the last ${w} days`;
}
