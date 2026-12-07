import { describe, expect, it } from "vitest";

import type { MrRow } from "@/bindings/MrRow";
import type { MrStage } from "@/bindings/MrStage";
import { MR_ROW_WORKSPACE_DEFAULTS, MR_WORKSPACE_DEFAULTS } from "@/lib/mock-data";
import {
  DEFAULT_BOARD_FILTERS,
  arrowOf,
  buildColumns,
  canDrag,
  cardActions,
  columnOf,
  daysInStage,
  dropAction,
  filterBoard,
  filtersFromRoute,
  idleFor,
  involves,
  isDefaultBoardFilters,
  isIdle,
  isStuck,
  keepSelection,
  labelsOf,
  locate,
  moveOnBoard,
  peopleOf,
} from "./board-logic";

const NOW = Date.parse("2026-12-07T12:00:00Z");
const daysAgo = (d: number) => new Date(NOW - d * 86_400_000).toISOString();

function row(id: number, stage: MrStage, p: Partial<MrRow> = {}): MrRow {
  return {
    ...MR_WORKSPACE_DEFAULTS,
    ...MR_ROW_WORKSPACE_DEFAULTS,
    id,
    project_id: 1,
    iid: id,
    title: `MR ${id}`,
    description: "",
    author: "ravi",
    source_branch: `feat/${id}`,
    target_branch: "develop",
    web_url: "",
    draft: stage === "draft",
    labels: [],
    head_sha: "",
    base_sha: "",
    start_sha: "",
    last_reviewed_sha: null,
    additions: 0,
    deletions: 0,
    state: stage === "merged" ? "merged" : stage === "closed" ? "closed" : "opened",
    updated_at: daysAgo(1),
    created_at: daysAgo(5),
    project_name: "api",
    latest_run: null,
    finding_counts: { draft: 0, posted: 0, rejected: 0 },
    ci_summary: { passed: 0, failed: 0, running: 0, total: 0 },
    stage,
    stage_info: { stage, waiting_role: "nobody", waiting_on: [], blockers: [] },
    ...p,
  };
}

describe("filters", () => {
  const rows = [
    row(1, "needs_review", { mine: true, labels: ["bug"] }),
    row(2, "approved", { your_turn: "ready_to_merge", project_id: 2, author: "meera" }),
    row(3, "draft", { assignees: ["asha"], labels: ["ui", "bug"], title: "Fix login" }),
    row(4, "ready", { reviewers: [{ username: "Tom", state: "approved" }] }),
  ];
  const ids = (f: Partial<typeof DEFAULT_BOARD_FILTERS>) => filterBoard(rows, { ...DEFAULT_BOARD_FILTERS, ...f }).map((r) => r.id);

  it("scopes to mine and waiting on me", () => {
    expect(ids({})).toEqual([1, 2, 3, 4]);
    expect(ids({ scope: "mine" })).toEqual([1]);
    expect(ids({ scope: "waiting" })).toEqual([2]);
  });

  it("filters by project, person, label and text", () => {
    expect(ids({ projectId: 2 })).toEqual([2]);
    expect(ids({ person: "asha" })).toEqual([3]);
    expect(ids({ person: "tom" })).toEqual([4]);
    expect(ids({ person: "meera" })).toEqual([2]);
    expect(ids({ label: "bug" })).toEqual([1, 3]);
    expect(ids({ query: "login" })).toEqual([3]);
    expect(ids({ query: "!4" })).toEqual([4]);
  });

  it("involves matches author, assignees and reviewers, ignoring case and @", () => {
    const r = row(1, "needs_review", { author: "Ravi", assignees: ["@asha"], reviewers: [{ username: "tom", state: "pending" }] });
    expect(involves(r, "ravi")).toBe(true);
    expect(involves(r, "asha")).toBe(true);
    expect(involves(r, "@Tom")).toBe(true);
    expect(involves(r, "meera")).toBe(false);
  });

  it("starts from the route filter", () => {
    expect(filtersFromRoute(undefined)).toEqual(DEFAULT_BOARD_FILTERS);
    expect(filtersFromRoute({ scope: "waiting", person: "ravi", projectId: 3 })).toEqual({ ...DEFAULT_BOARD_FILTERS, scope: "waiting", person: "ravi", projectId: 3 });
    expect(isDefaultBoardFilters(DEFAULT_BOARD_FILTERS)).toBe(true);
    expect(isDefaultBoardFilters({ ...DEFAULT_BOARD_FILTERS, query: "  " })).toBe(true);
    expect(isDefaultBoardFilters({ ...DEFAULT_BOARD_FILTERS, label: "bug" })).toBe(false);
  });

  it("lists people and labels once, sorted", () => {
    expect(peopleOf(rows)).toEqual(["asha", "meera", "ravi", "Tom"]);
    expect(labelsOf(rows)).toEqual(["bug", "ui"]);
  });
});

describe("columns", () => {
  it("puts merged and closed in the last column", () => {
    expect(columnOf(row(1, "closed"))).toBe("merged");
    expect(columnOf(row(1, "merged"))).toBe("merged");
    // live stage_info wins over the stored stage
    expect(columnOf(row(1, "needs_review", { stage_info: { stage: "approved", waiting_role: "author", waiting_on: [], blockers: [] } }))).toBe("approved");
  });

  it("builds six columns in stage order, longest in stage first", () => {
    const cols = buildColumns([
      row(1, "needs_review", { stage_since: daysAgo(1) }),
      row(2, "needs_review", { stage_since: daysAgo(4) }),
      row(3, "merged", { merged_at: daysAgo(3) }),
      row(4, "closed", { closed_at: daysAgo(1) }),
      row(5, "draft"),
    ]);
    expect(cols.map((c) => c.key)).toEqual(["draft", "needs_review", "changes_requested", "approved", "ready", "merged"]);
    expect(cols[0].rows.map((r) => r.id)).toEqual([5]);
    expect(cols[1].rows.map((r) => r.id)).toEqual([2, 1]);
    expect(cols[2].rows).toEqual([]);
    expect(cols[5].rows.map((r) => r.id)).toEqual([4, 3]);
  });
});

describe("idle and stuck", () => {
  it("counts idle days from updated_at and stage days from stage_since", () => {
    const r = row(1, "needs_review", { updated_at: daysAgo(4), stage_since: daysAgo(8) });
    expect(idleFor(r, NOW)).toBe(4);
    expect(daysInStage(r, NOW)).toBe(8);
    expect(daysInStage(row(1, "needs_review", { stage_since: null, created_at: daysAgo(2) }), NOW)).toBe(2);
  });

  it("flags open MRs past the thresholds only", () => {
    const r = row(1, "needs_review", { updated_at: daysAgo(4), stage_since: daysAgo(8) });
    expect(isIdle(r, 3, NOW)).toBe(true);
    expect(isIdle(r, 4, NOW)).toBe(false);
    expect(isStuck(r, 7, NOW)).toBe(true);
    expect(isStuck(r, 8, NOW)).toBe(false);
    const merged = row(2, "merged", { updated_at: daysAgo(20), stage_since: daysAgo(20) });
    expect(isIdle(merged, 3, NOW)).toBe(false);
    expect(isStuck(merged, 7, NOW)).toBe(false);
  });
});

describe("drag and drop", () => {
  it("allows only Draft ↔ Needs review", () => {
    expect(dropAction("draft", "needs_review")).toEqual({ type: "set_draft", draft: false });
    expect(dropAction("needs_review", "draft")).toEqual({ type: "set_draft", draft: true });
    expect(dropAction("needs_review", "approved")).toBeNull();
    expect(dropAction("approved", "ready")).toBeNull();
    expect(dropAction("ready", "merged")).toBeNull();
    expect(dropAction("draft", "draft")).toBeNull();
    expect(dropAction("draft", "ready")).toBeNull();
  });

  it("only picks up open draft and needs-review cards", () => {
    expect(canDrag(row(1, "draft"))).toBe(true);
    expect(canDrag(row(1, "needs_review"))).toBe(true);
    expect(canDrag(row(1, "approved"))).toBe(false);
    expect(canDrag(row(1, "merged"))).toBe(false);
  });
});

describe("keyboard", () => {
  const cols = buildColumns([
    row(1, "draft", { stage_since: daysAgo(3) }),
    row(2, "draft", { stage_since: daysAgo(2) }),
    row(3, "draft", { stage_since: daysAgo(1) }),
    row(4, "needs_review"),
    row(5, "ready", { stage_since: daysAgo(2) }),
    row(6, "ready", { stage_since: daysAgo(1) }),
  ]);

  it("locates a card", () => {
    expect(locate(cols, 3)).toEqual({ col: 0, row: 2 });
    expect(locate(cols, 6)).toEqual({ col: 4, row: 1 });
    expect(locate(cols, 99)).toBeNull();
    expect(locate(cols, null)).toBeNull();
  });

  it("selects the first card when nothing is selected", () => {
    expect(moveOnBoard(cols, null, "down")).toBe(1);
    expect(moveOnBoard(cols, 99, "right")).toBe(1);
    expect(moveOnBoard(buildColumns([]), null, "down")).toBeNull();
  });

  it("moves up and down within a column, clamped", () => {
    expect(moveOnBoard(cols, 1, "down")).toBe(2);
    expect(moveOnBoard(cols, 3, "down")).toBe(3);
    expect(moveOnBoard(cols, 2, "up")).toBe(1);
    expect(moveOnBoard(cols, 1, "up")).toBe(1);
  });

  it("moves left and right, skipping empty columns and clamping the row", () => {
    expect(moveOnBoard(cols, 3, "right")).toBe(4);
    expect(moveOnBoard(cols, 4, "right")).toBe(5);
    expect(moveOnBoard(cols, 2, "right")).toBe(4);
    expect(moveOnBoard(cols, 6, "left")).toBe(4);
    expect(moveOnBoard(cols, 1, "left")).toBe(1);
    expect(moveOnBoard(cols, 6, "right")).toBe(6);
  });

  it("maps arrow keys", () => {
    expect(arrowOf("ArrowLeft")).toBe("left");
    expect(arrowOf("ArrowDown")).toBe("down");
    expect(arrowOf("a")).toBeNull();
  });

  it("keeps the selection only while the card is shown", () => {
    expect(keepSelection(cols, 4)).toBe(4);
    expect(keepSelection(cols, 99)).toBeNull();
  });
});

describe("card actions", () => {
  it("offers approve before approval and merge after", () => {
    expect(cardActions(row(1, "needs_review"))).toEqual({ approve: true, merge: false });
    expect(cardActions(row(1, "needs_review", { mine: true }))).toEqual({ approve: false, merge: false });
    expect(cardActions(row(1, "approved"))).toEqual({ approve: false, merge: true });
    expect(cardActions(row(1, "ready"))).toEqual({ approve: false, merge: true });
    expect(cardActions(row(1, "draft"))).toEqual({ approve: false, merge: false });
    expect(cardActions(row(1, "merged"))).toEqual({ approve: false, merge: false });
  });
});
