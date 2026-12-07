import { describe, expect, it } from "vitest";

import type { TimelineRow } from "@/bindings/TimelineRow";
import {
  axisTicks,
  DAY_MS,
  daysShort,
  groupTimeline,
  markKindLabel,
  markTitle,
  matchesTimeline,
  mergedPct,
  pctAt,
  rowFlags,
  rowStartPct,
  sortTimeline,
  spanBox,
  tickStep,
  windowStart,
} from "./timeline-logic";

const NOW = Date.parse("2026-12-07T12:00:00Z");
const iso = (daysAgo: number) => new Date(NOW - daysAgo * DAY_MS).toISOString();

function row(p: Partial<TimelineRow> = {}): TimelineRow {
  return {
    mr_id: 1,
    project_id: 10,
    project_name: "api",
    iid: 42,
    title: "Fix webhook retries",
    author: "ravi",
    assignees: [],
    state: "opened",
    stage: "needs_review",
    created_at: iso(5),
    ended_at: null,
    open_days: 5,
    idle_days: 1,
    stage_days: 2,
    segments: [],
    marks: [],
    partial: false,
    ...p,
  };
}

describe("window maths", () => {
  const start = windowStart(NOW, 14);

  it("windowStart goes back whole days and never below one", () => {
    expect(NOW - start).toBe(14 * DAY_MS);
    expect(NOW - windowStart(NOW, 0)).toBe(DAY_MS);
  });

  it("pctAt maps and clamps", () => {
    expect(pctAt(iso(14), start, NOW)).toBe(0);
    expect(pctAt(iso(7), start, NOW)).toBeCloseTo(50);
    expect(pctAt(iso(0), start, NOW)).toBe(100);
    expect(pctAt(iso(30), start, NOW)).toBe(0);
    expect(pctAt(new Date(NOW + DAY_MS).toISOString(), start, NOW)).toBe(100);
    expect(pctAt("nope", start, NOW)).toBeNull();
    expect(pctAt(null, start, NOW)).toBeNull();
  });

  it("spanBox gives left and width, null for empty spans", () => {
    const b = spanBox(iso(7), iso(3.5), start, NOW)!;
    expect(b.left).toBeCloseTo(50);
    expect(b.width).toBeCloseTo(25);
    expect(spanBox(iso(20), iso(16), start, NOW)).toBeNull();
    expect(spanBox(iso(3), iso(3), start, NOW)).toBeNull();
  });

  it("mergedPct only for merged rows ending in the window", () => {
    expect(mergedPct(row({ state: "merged", ended_at: iso(7) }), start, NOW)).toBeCloseTo(50);
    expect(mergedPct(row({ state: "closed", ended_at: iso(7) }), start, NOW)).toBeNull();
    expect(mergedPct(row({ state: "merged", ended_at: iso(20) }), start, NOW)).toBeNull();
    expect(mergedPct(row(), start, NOW)).toBeNull();
  });

  it("rowStartPct is the leftmost segment start", () => {
    const r = row({
      segments: [
        { stage: "draft", from: iso(10.5), to: iso(7) },
        { stage: "needs_review", from: iso(7), to: iso(0) },
      ],
    });
    expect(rowStartPct(r, start, NOW)).toBeCloseTo(25);
    expect(rowStartPct(row(), start, NOW)).toBeNull();
  });
});

describe("axisTicks", () => {
  it("steps by window", () => {
    expect(tickStep(7)).toBe(1);
    expect(tickStep(14)).toBe(2);
    expect(tickStep(30)).toBe(5);
  });

  it("labels from -Nd to now", () => {
    const t = axisTicks(14);
    expect(t[0]).toEqual({ pct: 0, label: "-14d" });
    expect(t.map((x) => x.label)).toEqual(["-14d", "-12d", "-10d", "-8d", "-6d", "-4d", "-2d", "now"]);
    expect(t[t.length - 1].pct).toBe(100);
    expect(axisTicks(30).map((x) => x.label)).toEqual(["-30d", "-25d", "-20d", "-15d", "-10d", "-5d", "now"]);
    expect(axisTicks(7)).toHaveLength(8);
  });
});

describe("rowFlags", () => {
  it("flags idle and stuck strictly above the thresholds", () => {
    expect(rowFlags(row({ idle_days: 4.6, stage_days: 8.2, stage: "changes_requested" }), 3, 7)).toEqual({
      idle: 4,
      stuck: { stage: "changes_requested", days: 8 },
    });
    expect(rowFlags(row({ idle_days: 3, stage_days: 7 }), 3, 7)).toEqual({ idle: null, stuck: null });
  });

  it("never flags merged or closed rows", () => {
    expect(rowFlags(row({ state: "merged", ended_at: iso(1), idle_days: 9, stage_days: 9 }), 3, 7)).toEqual({ idle: null, stuck: null });
    expect(rowFlags(row({ state: "closed", ended_at: iso(1), idle_days: 9, stage_days: 9 }), 3, 7)).toEqual({ idle: null, stuck: null });
  });
});

describe("labels", () => {
  it("daysShort", () => {
    expect(daysShort(0.4)).toBe("<1d");
    expect(daysShort(5.9)).toBe("5d");
  });

  it("markKindLabel and markTitle", () => {
    expect(markKindLabel("pushed")).toBe("Push");
    expect(markKindLabel("marked_ready")).toBe("Marked ready");
    const t = markTitle({ kind: "approved", at: iso(1), actor: "meera" }, "en-GB");
    expect(t.startsWith("Approval · meera · ")).toBe(true);
    expect(markTitle({ kind: "pushed", at: "bad", actor: "" })).toBe("Push · someone · bad");
  });
});

describe("filter, sort, group", () => {
  it("matches title, !iid, author and project", () => {
    const r = row();
    expect(matchesTimeline(r, "")).toBe(true);
    expect(matchesTimeline(r, "WEBHOOK")).toBe(true);
    expect(matchesTimeline(r, "!42")).toBe(true);
    expect(matchesTimeline(r, "ravi")).toBe(true);
    expect(matchesTimeline(r, "api")).toBe(true);
    expect(matchesTimeline(r, "meera")).toBe(false);
  });

  it("sorts open first, then newest", () => {
    const rows = [
      row({ mr_id: 1, state: "merged", ended_at: iso(1), created_at: iso(1) }),
      row({ mr_id: 2, created_at: iso(5) }),
      row({ mr_id: 3, created_at: iso(2) }),
      row({ mr_id: 4, state: "closed", ended_at: iso(1), created_at: iso(6) }),
    ];
    expect(sortTimeline(rows).map((r) => r.mr_id)).toEqual([3, 2, 1, 4]);
  });

  it("by MR is a single unlabelled group, empty for no rows", () => {
    const rows = [row({ mr_id: 1 }), row({ mr_id: 2 })];
    expect(groupTimeline(rows, "mr")).toEqual([{ key: "all", label: null, rows }]);
    expect(groupTimeline([], "mr")).toEqual([]);
  });

  it("by person groups case-insensitively, most open first", () => {
    const rows = [
      row({ mr_id: 1, author: "ravi", state: "merged", ended_at: iso(1) }),
      row({ mr_id: 2, author: "Meera" }),
      row({ mr_id: 3, author: "meera" }),
      row({ mr_id: 4, author: "Ravi" }),
      row({ mr_id: 5, author: "tom", state: "merged", ended_at: iso(1) }),
    ];
    const g = groupTimeline(rows, "person");
    expect(g.map((x) => [x.label, x.rows.map((r) => r.mr_id)])).toEqual([
      ["Meera", [2, 3]],
      ["ravi", [1, 4]],
      ["tom", [5]],
    ]);
  });

  it("by project keys on project id", () => {
    const rows = [
      row({ mr_id: 1, project_id: 1, project_name: "web" }),
      row({ mr_id: 2, project_id: 2, project_name: "api" }),
      row({ mr_id: 3, project_id: 1, project_name: "web" }),
    ];
    const g = groupTimeline(rows, "project");
    expect(g.map((x) => [x.label, x.rows.length])).toEqual([
      ["web", 2],
      ["api", 1],
    ]);
  });
});
