// Pure logic for the People screen: column sorting, the summary strip and small display helpers.
import type { MrRef } from "@/bindings/MrRef";
import type { PersonStats } from "@/bindings/PersonStats";

export const DAY_MS = 86_400_000;

export type PeopleWindow = "30" | "90";
export const PEOPLE_WINDOWS: { value: PeopleWindow; label: string }[] = [
  { value: "30", label: "30d" },
  { value: "90", label: "90d" },
];
export const DEFAULT_PEOPLE_WINDOW: PeopleWindow = "30";

export type PeopleSortKey = "person" | "authored" | "assigned" | "reviews" | "waiting" | "oldest" | "merged" | "median";
export type SortDir = "asc" | "desc";
export type PeopleSort = { key: PeopleSortKey; dir: SortDir };
export const DEFAULT_PEOPLE_SORT: PeopleSort = { key: "waiting", dir: "desc" };

/** First click on a column: names ascend, numbers (and oldest wait, i.e. longest) descend. */
export function defaultDir(key: PeopleSortKey): SortDir {
  return key === "person" || key === "median" ? "asc" : "desc";
}

/** Header click: same column flips, a new column starts at its default direction. */
export function nextSort(cur: PeopleSort, key: PeopleSortKey): PeopleSort {
  if (cur.key === key) return { key, dir: cur.dir === "asc" ? "desc" : "asc" };
  return { key, dir: defaultDir(key) };
}

function ts(iso: string | null | undefined): number | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  return Number.isNaN(t) ? null : t;
}

/**
 * Sort value for a column. "oldest" is the wait length in ms (bigger = waited longer), so desc
 * puts the longest wait first. Missing values return null and always sort last.
 */
export function sortValue(p: PersonStats, key: PeopleSortKey, now: number): number | string | null {
  switch (key) {
    case "person":
      return p.username.toLowerCase();
    case "authored":
      return p.authored_open;
    case "assigned":
      return p.assigned_open;
    case "reviews":
      return p.reviewing_open;
    case "waiting":
      return p.waiting_on_them.length;
    case "oldest": {
      const t = ts(p.oldest_wait_since);
      return t == null ? null : Math.max(0, now - t);
    }
    case "merged":
      return p.merged;
    case "median":
      return p.median_merge_hours;
  }
}

export function sortPeople(people: PersonStats[], sort: PeopleSort, now: number = Date.now()): PersonStats[] {
  const mul = sort.dir === "asc" ? 1 : -1;
  return [...people].sort((a, b) => {
    const va = sortValue(a, sort.key, now);
    const vb = sortValue(b, sort.key, now);
    if (va == null && vb != null) return 1;
    if (vb == null && va != null) return -1;
    if (va != null && vb != null && va !== vb) {
      const c = typeof va === "string" ? va.localeCompare(vb as string) : (va as number) - (vb as number);
      if (c) return c * mul;
    }
    // Ties: more waiting first, then name.
    return b.waiting_on_them.length - a.waiting_on_them.length || a.username.localeCompare(b.username);
  });
}

/** Days (fractional) since the oldest wait started; null when nothing waits on them. */
export function waitDays(p: Pick<PersonStats, "oldest_wait_since">, now: number = Date.now()): number | null {
  const t = ts(p.oldest_wait_since);
  return t == null ? null : Math.max(0, (now - t) / DAY_MS);
}

/** Up to `max` MR refs to show inline, plus how many more there are. */
export function waitingPreview(refs: MrRef[], max = 2): { shown: MrRef[]; more: number } {
  return { shown: refs.slice(0, max), more: Math.max(0, refs.length - max) };
}

/** Median of a list (null when empty). */
export function median(xs: number[]): number | null {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

export type PeopleSummary = {
  /** Distinct open MRs whose next move belongs to someone. */
  waitingMrs: number;
  /** People whose oldest wait is longer than the idle threshold. */
  overIdle: number;
  /**
   * Team median time to merge in hours. Per-MR times aren't sent, so each person's median is
   * weighted by how many MRs they merged; null when nobody merged in the window.
   */
  medianMergeHours: number | null;
  /** MRs merged in the window, across everyone. */
  merged: number;
};

export function peopleSummary(people: PersonStats[], idleDays: number, now: number = Date.now()): PeopleSummary {
  const ids = new Set<number>();
  let overIdle = 0;
  const weighted: number[] = [];
  let merged = 0;
  for (const p of people) {
    for (const r of p.waiting_on_them) ids.add(r.mr_id);
    const d = waitDays(p, now);
    if (d != null && d > idleDays) overIdle++;
    merged += p.merged;
    if (p.median_merge_hours != null && p.merged > 0) for (let i = 0; i < p.merged; i++) weighted.push(p.median_merge_hours);
  }
  return { waitingMrs: ids.size, overIdle, medianMergeHours: median(weighted), merged };
}
