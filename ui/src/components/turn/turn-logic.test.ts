import { describe, expect, it } from "vitest";

import type { MrRow } from "@/bindings/MrRow";
import type { TurnReason } from "@/bindings/TurnReason";
import { MR_ROW_WORKSPACE_DEFAULTS, MR_WORKSPACE_DEFAULTS } from "@/lib/mock-data";
import { TURN_ORDER, buildTurnGroups, turnAction, turnIds } from "./turn-logic";

function row(id: number, your_turn: TurnReason | null, p: Partial<MrRow> = {}): MrRow {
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
    draft: false,
    labels: [],
    head_sha: "",
    base_sha: "",
    start_sha: "",
    last_reviewed_sha: null,
    additions: 0,
    deletions: 0,
    state: "opened",
    updated_at: "2026-12-06T10:00:00Z",
    created_at: "2026-12-01T10:00:00Z",
    project_name: "api",
    latest_run: null,
    finding_counts: { draft: 0, posted: 0, rejected: 0 },
    ci_summary: { passed: 0, failed: 0, running: 0, total: 0 },
    your_turn,
    ...p,
  };
}

describe("buildTurnGroups", () => {
  it("keeps only your-turn rows, grouped in reason order, longest waiting first", () => {
    const groups = buildTurnGroups([
      row(1, "review_requested", { stage_since: "2026-12-05T10:00:00Z" }),
      row(2, null),
      row(3, "blocked"),
      row(4, "review_requested", { stage_since: "2026-12-02T10:00:00Z" }),
      row(5, "ready_to_merge"),
      row(6, "ci_failed"),
      row(7, "changes_requested"),
      row(8, "ready_to_merge", { state: "merged" }),
    ]);
    expect(groups.map((g) => g.reason)).toEqual(TURN_ORDER);
    expect(groups[1].rows.map((r) => r.id)).toEqual([4, 1]);
    expect(groups[0].rows.map((r) => r.id)).toEqual([5]);
    expect(turnIds(groups)).toEqual([5, 4, 1, 7, 6, 3]);
  });

  it("drops empty groups", () => {
    expect(buildTurnGroups([row(1, null)])).toEqual([]);
    expect(buildTurnGroups([row(1, "ci_failed")]).map((g) => g.reason)).toEqual(["ci_failed"]);
  });
});

describe("turnAction", () => {
  it("picks the primary quick button per reason", () => {
    expect(turnAction("review_requested")).toEqual({ label: "Review", kind: "tab", tab: "changes" });
    expect(turnAction("ready_to_merge")).toEqual({ label: "Merge…", kind: "merge" });
    expect(turnAction("ci_failed")).toEqual({ label: "Pipeline", kind: "tab", tab: "pipeline" });
    expect(turnAction("changes_requested")).toEqual({ label: "Conversation", kind: "tab", tab: "conversation" });
    expect(turnAction("blocked")).toBeNull();
  });
});
