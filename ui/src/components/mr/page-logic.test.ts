import { describe, expect, it } from "vitest";

import type { ForgeDiscussion } from "@/bindings/ForgeDiscussion";
import type { MrRow } from "@/bindings/MrRow";
import { noteText, checklistSummary, commitMarks, eventText, mergeChecklist, pageActions, parseLabels, parseNames, sortThreads } from "./page-logic";

const base = {
  stage_info: { stage: "ready", waiting_role: "author", waiting_on: ["vinay"], blockers: [] },
  approved_by: ["ravi"],
  approvals_left: 0,
  pipeline: { id: "1", status: "success", web_url: "", sha: "abc" },
  has_conflicts: false,
  unresolved_threads: 0,
  latest_run: null,
  state: "opened",
  merge_status: "mergeable",
} as unknown as MrRow;

describe("mergeChecklist", () => {
  it("is all green for a ready MR", () => {
    const items = mergeChecklist(base);
    expect(items.every((i) => i.state === "ok")).toBe(true);
    expect(items.find((i) => i.key === "approvals")?.label).toBe("Approved by ravi");
    expect(checklistSummary(items, "opened")).toBe("Ready to merge");
  });

  it("turns blockers into failing lines", () => {
    const row = {
      ...base,
      stage_info: {
        ...base.stage_info,
        blockers: [{ kind: "needs_approval", left: 2 }, { kind: "ci_failed" }, { kind: "unresolved_threads", count: 1 }, { kind: "conflicts" }],
      },
    } as MrRow;
    const items = mergeChecklist(row);
    const fails = items.filter((i) => i.state === "fail").map((i) => i.label);
    expect(fails).toEqual(["Needs 2 more approvals", "Pipeline failed", "Conflicts with the target branch", "1 unresolved thread"]);
    expect(checklistSummary(items, "opened")).toBe("4 things block the merge");
  });

  it("marks a running pipeline and missing thread info as wait / unknown", () => {
    const row = { ...base, unresolved_threads: null, stage_info: { ...base.stage_info, blockers: [{ kind: "ci_running" }] } } as MrRow;
    const items = mergeChecklist(row);
    expect(items.find((i) => i.key === "pipeline")?.state).toBe("wait");
    expect(items.find((i) => i.key === "threads")?.state).toBe("unknown");
    expect(checklistSummary(items, "opened")).toBe("1 check still running");
    expect(checklistSummary(items, "merged")).toBe("Merged");
  });
});

describe("pageActions", () => {
  const all = ["approve", "unapprove", "merge", "request_changes", "set_draft", "rebase", "close", "reopen", "retry_pipeline", "comment", "reply", "resolve", "set_assignees", "set_reviewers", "set_labels"] as const;
  const row = { state: "opened", draft: false, author: "ravi", approved_by: [], pipeline: { status: "failed" } } as unknown as MrRow;

  it("offers approve to a reviewer, not to the author", () => {
    expect(pageActions(row, [...all], "vinay", false).approve).toBe(true);
    expect(pageActions(row, [...all], "ravi", false).approve).toBe(false);
    expect(pageActions(row, [...all], "ravi", false).requestChanges).toBe(false);
  });

  it("swaps approve for withdraw once you approved", () => {
    const a = pageActions({ ...row, approved_by: ["vinay"] }, [...all], "vinay", false);
    expect(a.approve).toBe(false);
    expect(a.unapprove).toBe(true);
  });

  it("offers nothing while posting is paused or the forge can't", () => {
    const a = pageActions(row, [...all], "vinay", true);
    expect(Object.values(a).filter((v) => v === true)).toEqual([]);
    expect(pageActions(row, ["comment"], "vinay", false).merge).toBe(false);
  });

  it("drafts can be marked ready but not merged; closed MRs can be reopened", () => {
    const d = pageActions({ ...row, draft: true }, [...all], "vinay", false);
    expect(d.markReady).toBe(true);
    expect(d.merge).toBe(false);
    expect(pageActions({ ...row, state: "closed" }, [...all], "vinay", false).reopen).toBe(true);
    expect(pageActions(row, [...all], "vinay", false).retryPipeline).toBe(true);
  });
});

describe("commitMarks", () => {
  const commits = [
    { sha: "ccc333", title: "c", author: "a", at: "" },
    { sha: "bbb222", title: "b", author: "a", at: "" },
    { sha: "aaa111", title: "a", author: "a", at: "" },
  ];
  it("marks commits newer than the reviewed one", () => {
    const m = commitMarks(commits, "bbb222");
    expect([...m.fresh]).toEqual(["ccc333"]);
    expect(m.reviewedFound).toBe(true);
  });
  it("handles unknown or missing review shas", () => {
    expect(commitMarks(commits, null).reviewedFound).toBe(false);
    expect(commitMarks(commits, "zzz").fresh.size).toBe(0);
  });
});

describe("sortThreads", () => {
  const t = (id: string, resolvable: boolean, resolved: boolean, at: string): ForgeDiscussion => ({
    id,
    resolvable,
    resolved,
    notes: [{ id: id + "n", author: "x", body: "b", path: null, line: null, created_at: at }],
  });
  it("puts unresolved threads first and can hide the rest", () => {
    const ds = [t("1", true, true, "2026-01-03"), t("2", false, false, "2026-01-05"), t("3", true, false, "2026-01-01")];
    expect(sortThreads(ds, false).map((d) => d.id)).toEqual(["3", "2", "1"]);
    expect(sortThreads(ds, true).map((d) => d.id)).toEqual(["3"]);
  });
});

describe("eventText", () => {
  it("names stage changes and actors", () => {
    expect(eventText({ kind: "stage", actor: "", detail: "needs_review>approved", source: "warden" })).toBe("Stage: Needs review → Approved");
    expect(eventText({ kind: "approved", actor: "ravi", detail: "", source: "forge" })).toBe("ravi approved");
    expect(eventText({ kind: "review_requested", actor: "tom", detail: "vinay", source: "forge" })).toBe("tom asked for a review: vinay");
  });
});

describe("parse helpers", () => {
  it("splits names and labels", () => {
    expect(parseNames("@ravi, meera  ravi")).toEqual(["ravi", "meera"]);
    expect(parseLabels("bug, needs design ,bug")).toEqual(["bug", "needs design"]);
  });
});

describe("noteText", () => {
  it("drops hidden HTML comment markers", () => {
    expect(noteText("**Major** - log line\n\n<!-- warden:fp=abc -->")).toBe("**Major** - log line");
  });
});
