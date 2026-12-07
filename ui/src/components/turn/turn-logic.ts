// Pure helpers for "Your turn": MRs whose next move is yours, grouped by why.
import type { MrRow } from "@/bindings/MrRow";
import type { TurnReason } from "@/bindings/TurnReason";
import type { MrTab } from "@/lib/nav";

/** Group order: the quickest wins first. */
export const TURN_ORDER: TurnReason[] = ["ready_to_merge", "review_requested", "changes_requested", "ci_failed", "blocked"];

export type TurnGroup = { reason: TurnReason; rows: MrRow[] };

function time(iso: string | null | undefined): number {
  const t = iso ? Date.parse(iso) : NaN;
  return Number.isNaN(t) ? 0 : t;
}

/** Non-empty groups in TURN_ORDER; inside a group the longest-waiting MR comes first. */
export function buildTurnGroups(rows: MrRow[]): TurnGroup[] {
  return TURN_ORDER.map((reason) => ({
    reason,
    rows: rows
      .filter((r) => r.your_turn === reason && r.state !== "merged" && r.state !== "closed")
      .sort((a, b) => time(a.stage_since ?? a.created_at) - time(b.stage_since ?? b.created_at) || a.id - b.id),
  })).filter((g) => g.rows.length > 0);
}

/** Row ids in display order (for ↑↓). */
export function turnIds(groups: TurnGroup[]): number[] {
  return groups.flatMap((g) => g.rows.map((r) => r.id));
}

export type TurnAction = { label: string; kind: "tab"; tab: MrTab } | { label: string; kind: "merge" } | null;

/** The primary quick button for a reason (`null` = only "Open"). */
export function turnAction(reason: TurnReason): TurnAction {
  switch (reason) {
    case "review_requested":
      return { label: "Review", kind: "tab", tab: "changes" };
    case "ready_to_merge":
      return { label: "Merge…", kind: "merge" };
    case "ci_failed":
      return { label: "Pipeline", kind: "tab", tab: "pipeline" };
    case "changes_requested":
      return { label: "Conversation", kind: "tab", tab: "conversation" };
    case "blocked":
      return null;
  }
}
