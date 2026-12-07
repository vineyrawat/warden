// Pure helpers for the Board (MR workspace Phase 4): filters, stage columns, idle / stuck flags,
// which drag moves are allowed, and arrow-key navigation across the columns.
import type { MrAction } from "@/bindings/MrAction";
import type { MrRow } from "@/bindings/MrRow";
import type { MrStage } from "@/bindings/MrStage";
import { STAGES, daysSince, matchesText, rowStage } from "@/components/mr/stage";
import type { BoardFilter } from "@/lib/nav";

// ---- filters ----------------------------------------------------------------------------------

export type BoardScope = "all" | "mine" | "waiting";

export const SCOPES: { value: BoardScope; label: string }[] = [
  { value: "all", label: "All" },
  { value: "mine", label: "Mine" },
  { value: "waiting", label: "Waiting on me" },
];

export type BoardFilters = {
  scope: BoardScope;
  projectId: number | null;
  /** Matches the author, an assignee or a reviewer. */
  person: string | null;
  label: string | null;
  query: string;
};

export const DEFAULT_BOARD_FILTERS: BoardFilters = { scope: "all", projectId: null, person: null, label: null, query: "" };

/** Filters a route asked for (People → board links, sidebar). */
export function filtersFromRoute(f: BoardFilter | undefined): BoardFilters {
  return {
    ...DEFAULT_BOARD_FILTERS,
    scope: f?.scope ?? "all",
    projectId: f?.projectId ?? null,
    person: f?.person ?? null,
  };
}

export function isDefaultBoardFilters(f: BoardFilters): boolean {
  return f.scope === "all" && f.projectId == null && f.person == null && f.label == null && !f.query.trim();
}

type PersonFields = Pick<MrRow, "author" | "assignees" | "reviewers">;

const same = (a: string, b: string) => a.replace(/^@/, "").toLowerCase() === b.replace(/^@/, "").toLowerCase();

/** True when `person` wrote the MR, is assigned to it or reviews it. */
export function involves(row: PersonFields, person: string): boolean {
  return same(row.author, person) || row.assignees.some((a) => same(a, person)) || row.reviewers.some((r) => same(r.username, person));
}

export function matchesBoard(row: MrRow, f: BoardFilters): boolean {
  if (f.scope === "mine" && !row.mine) return false;
  if (f.scope === "waiting" && row.your_turn == null) return false;
  if (f.projectId != null && row.project_id !== f.projectId) return false;
  if (f.person && !involves(row, f.person)) return false;
  if (f.label && !row.labels.includes(f.label)) return false;
  return matchesText(row, f.query);
}

export function filterBoard(rows: MrRow[], f: BoardFilters): MrRow[] {
  return rows.filter((r) => matchesBoard(r, f));
}

/** Everyone who appears on the rows (authors, assignees, reviewers), sorted. */
export function peopleOf(rows: PersonFields[]): string[] {
  const seen = new Map<string, string>();
  for (const r of rows) {
    for (const p of [r.author, ...r.assignees, ...r.reviewers.map((x) => x.username)]) {
      if (p && !seen.has(p.toLowerCase())) seen.set(p.toLowerCase(), p);
    }
  }
  return [...seen.values()].sort((a, b) => a.localeCompare(b));
}

export function labelsOf(rows: Pick<MrRow, "labels">[]): string[] {
  return [...new Set(rows.flatMap((r) => r.labels))].sort((a, b) => a.localeCompare(b));
}

// ---- columns ----------------------------------------------------------------------------------

/** Column a row sits in: merged and closed share the last column. */
export function columnOf(row: Pick<MrRow, "stage" | "stage_info" | "state">): MrStage {
  const s = rowStage(row);
  return s === "closed" ? "merged" : s;
}

export type BoardColumn = { key: MrStage; rows: MrRow[] };

function time(iso: string | null | undefined): number {
  const t = iso ? Date.parse(iso) : NaN;
  return Number.isNaN(t) ? 0 : t;
}

/** Open columns: longest in the stage first. Merged / closed: most recently finished first. */
export function compareInColumn(key: MrStage, a: MrRow, b: MrRow): number {
  if (key === "merged") {
    return time(b.merged_at ?? b.closed_at ?? b.updated_at) - time(a.merged_at ?? a.closed_at ?? a.updated_at) || b.id - a.id;
  }
  const sa = time(a.stage_since ?? a.created_at);
  const sb = time(b.stage_since ?? b.created_at);
  return sa - sb || a.id - b.id;
}

/** The six columns in STAGES order, empty ones included. */
export function buildColumns(rows: MrRow[]): BoardColumn[] {
  return STAGES.map((key) => ({
    key,
    rows: rows.filter((r) => columnOf(r) === key).sort((a, b) => compareInColumn(key, a, b)),
  }));
}

export function columnTitle(key: MrStage, label: (s: MrStage) => string): string {
  return key === "merged" ? "Merged / closed" : label(key);
}

// ---- flags ------------------------------------------------------------------------------------

export function isOpen(row: Pick<MrRow, "state">): boolean {
  return row.state !== "merged" && row.state !== "closed";
}

/** Days since anything happened on the MR. */
export function idleFor(row: Pick<MrRow, "updated_at">, now: number = Date.now()): number {
  return daysSince(row.updated_at, now);
}

/** Days the MR has sat in its current stage (from `stage_since`, else since it was opened). */
export function daysInStage(row: Pick<MrRow, "stage_since" | "created_at">, now: number = Date.now()): number {
  return daysSince(row.stage_since ?? row.created_at, now);
}

/** Open and no activity for more than `idleDays`. */
export function isIdle(row: Pick<MrRow, "state" | "updated_at">, idleDays: number, now: number = Date.now()): boolean {
  return isOpen(row) && idleDays > 0 && idleFor(row, now) > idleDays;
}

/** Open and in the same stage for more than `stuckDays`. */
export function isStuck(row: Pick<MrRow, "state" | "stage_since" | "created_at">, stuckDays: number, now: number = Date.now()): boolean {
  return isOpen(row) && stuckDays > 0 && daysInStage(row, now) > stuckDays;
}

// ---- drag and drop ----------------------------------------------------------------------------

/**
 * The action a drop runs, or `null` when the move isn't allowed. Only Draft ↔ Needs review can be
 * dragged; approve and merge stay as buttons with a confirm step.
 */
export function dropAction(from: MrStage, to: MrStage): MrAction | null {
  if (from === "draft" && to === "needs_review") return { type: "set_draft", draft: false };
  if (from === "needs_review" && to === "draft") return { type: "set_draft", draft: true };
  return null;
}

/** Cards that can be picked up at all (the only safe moves start in these columns). */
export function canDrag(row: Pick<MrRow, "stage" | "stage_info" | "state">): boolean {
  const c = columnOf(row);
  return isOpen(row) && (c === "draft" || c === "needs_review");
}

export const DRAG_HINT = "Only Draft ↔ Needs review can be dragged. Approve and merge from the card's buttons.";

// ---- keyboard ---------------------------------------------------------------------------------

export type Pos = { col: number; row: number };

export function locate(columns: Pick<BoardColumn, "rows">[], id: number | null): Pos | null {
  if (id == null) return null;
  for (let c = 0; c < columns.length; c++) {
    const r = columns[c].rows.findIndex((x) => x.id === id);
    if (r >= 0) return { col: c, row: r };
  }
  return null;
}

export type Arrow = "left" | "right" | "up" | "down";

/**
 * Next selected id for an arrow key. Up / down stay in the column (clamped); left / right jump to
 * the nearest non-empty column, keeping the row index where it fits. No selection → first card.
 */
export function moveOnBoard(columns: Pick<BoardColumn, "rows">[], current: number | null, arrow: Arrow): number | null {
  const pos = locate(columns, current);
  if (!pos) {
    const first = columns.find((c) => c.rows.length > 0);
    return first ? first.rows[0].id : null;
  }
  const col = columns[pos.col].rows;
  if (arrow === "up") return col[Math.max(0, pos.row - 1)].id;
  if (arrow === "down") return col[Math.min(col.length - 1, pos.row + 1)].id;
  const step = arrow === "left" ? -1 : 1;
  for (let c = pos.col + step; c >= 0 && c < columns.length; c += step) {
    const rows = columns[c].rows;
    if (rows.length) return rows[Math.min(rows.length - 1, pos.row)].id;
  }
  return current;
}

export function arrowOf(key: string): Arrow | null {
  switch (key) {
    case "ArrowLeft":
      return "left";
    case "ArrowRight":
      return "right";
    case "ArrowUp":
      return "up";
    case "ArrowDown":
      return "down";
    default:
      return null;
  }
}

/** Keep the selection while the card is on the board, else drop it. */
export function keepSelection(columns: Pick<BoardColumn, "rows">[], current: number | null): number | null {
  return locate(columns, current) ? current : null;
}

// ---- card actions -----------------------------------------------------------------------------

/** Buttons on a selected open card: Approve until it's approved, Merge… once approved / ready. */
export function cardActions(row: Pick<MrRow, "stage" | "stage_info" | "state" | "mine">): { approve: boolean; merge: boolean } {
  if (!isOpen(row)) return { approve: false, merge: false };
  const c = columnOf(row);
  return {
    approve: !row.mine && (c === "needs_review" || c === "changes_requested"),
    merge: c === "approved" || c === "ready",
  };
}
