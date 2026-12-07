import { describe, expect, it } from "vitest";

import type { MrRef } from "@/bindings/MrRef";
import type { PersonStats } from "@/bindings/PersonStats";
import {
  DAY_MS,
  DEFAULT_PEOPLE_SORT,
  defaultDir,
  median,
  nextSort,
  peopleSummary,
  sortPeople,
  sortValue,
  waitDays,
  waitingPreview,
} from "./people-logic";

const NOW = Date.parse("2026-12-07T12:00:00Z");
const iso = (daysAgo: number) => new Date(NOW - daysAgo * DAY_MS).toISOString();

const ref = (mr_id: number, since: string | null = null): MrRef => ({ mr_id, iid: mr_id * 10, title: `MR ${mr_id}`, project_name: "api", since });

function person(p: Partial<PersonStats> & { username: string }): PersonStats {
  return {
    authored_open: 0,
    assigned_open: 0,
    reviewing_open: 0,
    waiting_on_them: [],
    oldest_wait_since: null,
    merged: 0,
    median_merge_hours: null,
    ...p,
  };
}

const ravi = person({ username: "ravi", authored_open: 3, waiting_on_them: [ref(1, iso(5)), ref(2, iso(1))], oldest_wait_since: iso(5), merged: 4, median_merge_hours: 30 });
const meera = person({ username: "Meera", authored_open: 1, reviewing_open: 2, waiting_on_them: [ref(3, iso(9))], oldest_wait_since: iso(9), merged: 1, median_merge_hours: 80 });
const tom = person({ username: "tom", assigned_open: 2 });
const ana = person({ username: "ana", waiting_on_them: [ref(1, iso(2))], oldest_wait_since: iso(2) });

describe("sort state", () => {
  it("defaults to waiting desc", () => {
    expect(DEFAULT_PEOPLE_SORT).toEqual({ key: "waiting", dir: "desc" });
  });

  it("names and median start ascending, counts descending", () => {
    expect(defaultDir("person")).toBe("asc");
    expect(defaultDir("median")).toBe("asc");
    expect(defaultDir("merged")).toBe("desc");
    expect(defaultDir("oldest")).toBe("desc");
  });

  it("nextSort flips the same column and resets on a new one", () => {
    expect(nextSort({ key: "waiting", dir: "desc" }, "waiting")).toEqual({ key: "waiting", dir: "asc" });
    expect(nextSort({ key: "waiting", dir: "asc" }, "person")).toEqual({ key: "person", dir: "asc" });
  });
});

describe("sortPeople", () => {
  const all = [tom, ana, meera, ravi];

  it("by waiting desc with ties by name", () => {
    expect(sortPeople(all, { key: "waiting", dir: "desc" }, NOW).map((p) => p.username)).toEqual(["ravi", "ana", "Meera", "tom"]);
  });

  it("by person ascending is case-insensitive", () => {
    expect(sortPeople(all, { key: "person", dir: "asc" }, NOW).map((p) => p.username)).toEqual(["ana", "Meera", "ravi", "tom"]);
    expect(sortPeople(all, { key: "person", dir: "desc" }, NOW).map((p) => p.username)).toEqual(["tom", "ravi", "Meera", "ana"]);
  });

  it("oldest wait desc puts the longest wait first and nulls last in both directions", () => {
    expect(sortPeople(all, { key: "oldest", dir: "desc" }, NOW).map((p) => p.username)).toEqual(["Meera", "ravi", "ana", "tom"]);
    expect(sortPeople(all, { key: "oldest", dir: "asc" }, NOW).map((p) => p.username)).toEqual(["ana", "ravi", "Meera", "tom"]);
  });

  it("median keeps people without merges last", () => {
    expect(sortPeople(all, { key: "median", dir: "asc" }, NOW).map((p) => p.username)).toEqual(["ravi", "Meera", "ana", "tom"]);
    expect(sortPeople(all, { key: "median", dir: "desc" }, NOW).map((p) => p.username)).toEqual(["Meera", "ravi", "ana", "tom"]);
  });

  it("numeric columns", () => {
    expect(sortPeople(all, { key: "authored", dir: "desc" }, NOW)[0].username).toBe("ravi");
    expect(sortPeople(all, { key: "assigned", dir: "desc" }, NOW)[0].username).toBe("tom");
    expect(sortPeople(all, { key: "reviews", dir: "desc" }, NOW)[0].username).toBe("Meera");
    expect(sortPeople(all, { key: "merged", dir: "desc" }, NOW)[0].username).toBe("ravi");
  });

  it("does not mutate the input", () => {
    const copy = [...all];
    sortPeople(all, { key: "person", dir: "asc" }, NOW);
    expect(all).toEqual(copy);
  });

  it("sortValue for oldest is the wait length", () => {
    expect(sortValue(meera, "oldest", NOW)).toBe(9 * DAY_MS);
    expect(sortValue(tom, "oldest", NOW)).toBeNull();
  });
});

describe("helpers", () => {
  it("waitDays", () => {
    expect(waitDays(meera, NOW)).toBeCloseTo(9);
    expect(waitDays(tom, NOW)).toBeNull();
    expect(waitDays({ oldest_wait_since: "garbage" }, NOW)).toBeNull();
  });

  it("waitingPreview shows two and counts the rest", () => {
    const refs = [ref(1), ref(2), ref(3), ref(4)];
    const p = waitingPreview(refs);
    expect(p.shown.map((r) => r.mr_id)).toEqual([1, 2]);
    expect(p.more).toBe(2);
    expect(waitingPreview([ref(1)])).toEqual({ shown: [ref(1)], more: 0 });
  });

  it("median", () => {
    expect(median([])).toBeNull();
    expect(median([5, 1, 3])).toBe(3);
    expect(median([4, 1, 3, 2])).toBe(2.5);
  });
});

describe("peopleSummary", () => {
  it("counts distinct waiting MRs, people over idle and the weighted median", () => {
    const s = peopleSummary([tom, ana, meera, ravi], 3, NOW);
    // MR 1 waits on both ravi and ana: counted once.
    expect(s.waitingMrs).toBe(3);
    // meera (9d) and ravi (5d) are over 3 days; ana (2d) is not.
    expect(s.overIdle).toBe(2);
    // ravi's 30h x4 and meera's 80h x1 → median 30h.
    expect(s.medianMergeHours).toBe(30);
    expect(s.merged).toBe(5);
  });

  it("is empty-safe", () => {
    expect(peopleSummary([], 3, NOW)).toEqual({ waitingMrs: 0, overIdle: 0, medianMergeHours: null, merged: 0 });
  });
});
