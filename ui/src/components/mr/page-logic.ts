// Pure logic for the MR page: merge checklist, which actions to offer, commit markers, event text.
import type { ForgeCommit } from "@/bindings/ForgeCommit";
import type { ForgeDiscussion } from "@/bindings/ForgeDiscussion";
import type { MrActionKind } from "@/bindings/MrActionKind";
import type { MrEvent } from "@/bindings/MrEvent";
import type { MrRow } from "@/bindings/MrRow";
import type { MrStage } from "@/bindings/MrStage";
import { stageLabel } from "./stage";

export type CheckState = "ok" | "fail" | "wait" | "unknown";
export type CheckItem = { key: string; label: string; state: CheckState };

type ChecklistRow = Pick<
  MrRow,
  "stage_info" | "approved_by" | "approvals_left" | "pipeline" | "has_conflicts" | "unresolved_threads" | "latest_run" | "state" | "merge_status"
>;

/** The merge checklist the Overview tab shows, one line per thing the forge or Warden checks. */
export function mergeChecklist(row: ChecklistRow): CheckItem[] {
  const b = row.stage_info.blockers;
  const has = (k: string) => b.some((x) => x.kind === k);
  const items: CheckItem[] = [];

  items.push(has("draft") ? { key: "draft", label: "Marked as draft", state: "fail" } : { key: "draft", label: "Not a draft", state: "ok" });

  const need = b.find((x) => x.kind === "needs_approval");
  if (need && need.kind === "needs_approval") {
    items.push({ key: "approvals", label: need.left > 1 ? `Needs ${need.left} more approvals` : "Needs an approval", state: "fail" });
  } else {
    items.push({ key: "approvals", label: row.approved_by.length ? `Approved by ${row.approved_by.join(", ")}` : "Approved", state: "ok" });
  }

  const cr = b.find((x) => x.kind === "changes_requested");
  items.push(
    cr && cr.kind === "changes_requested"
      ? { key: "changes", label: `Changes requested by ${cr.by.join(", ")}`, state: "fail" }
      : { key: "changes", label: "No changes requested", state: "ok" },
  );

  if (has("ci_failed")) items.push({ key: "pipeline", label: "Pipeline failed", state: "fail" });
  else if (has("ci_running")) items.push({ key: "pipeline", label: "Pipeline still running", state: "wait" });
  else if (!row.pipeline) items.push({ key: "pipeline", label: "No pipeline on the forge", state: "unknown" });
  else items.push({ key: "pipeline", label: row.pipeline.status === "success" ? "Pipeline passed" : `Pipeline ${row.pipeline.status}`, state: row.pipeline.status === "success" ? "ok" : "unknown" });

  if (has("conflicts")) items.push({ key: "conflicts", label: "Conflicts with the target branch", state: "fail" });
  else if (has("needs_rebase")) items.push({ key: "conflicts", label: "Needs a rebase", state: "fail" });
  else if (row.has_conflicts == null) items.push({ key: "conflicts", label: "Conflicts not checked yet", state: "unknown" });
  else items.push({ key: "conflicts", label: "No conflicts", state: "ok" });

  const th = b.find((x) => x.kind === "unresolved_threads");
  if (th && th.kind === "unresolved_threads") {
    items.push({ key: "threads", label: th.count > 0 ? `${th.count} unresolved ${th.count === 1 ? "thread" : "threads"}` : "Unresolved threads", state: "fail" });
  } else if (row.unresolved_threads == null) {
    items.push({ key: "threads", label: "Thread state not reported by the forge", state: "unknown" });
  } else {
    items.push({ key: "threads", label: "All threads resolved", state: "ok" });
  }

  if (has("not_reviewed_by_warden")) items.push({ key: "warden", label: "Warden hasn't reviewed the latest commit", state: "wait" });
  else if (row.latest_run) items.push({ key: "warden", label: "Warden reviewed the latest commit", state: "ok" });

  const forge = b.find((x) => x.kind === "forge");
  if (forge && forge.kind === "forge") items.push({ key: "forge", label: `Forge says: ${forge.status}`, state: "fail" });

  return items;
}

/** "Ready to merge", "Merged", or "3 things block the merge". */
export function checklistSummary(items: CheckItem[], state: string): string {
  if (state === "merged") return "Merged";
  if (state === "closed") return "Closed without merging";
  const fails = items.filter((i) => i.state === "fail").length;
  const waits = items.filter((i) => i.state === "wait").length;
  if (fails === 0 && waits === 0) return "Ready to merge";
  if (fails === 0) return waits === 1 ? "1 check still running" : `${waits} checks still running`;
  return fails === 1 ? "1 thing blocks the merge" : `${fails} things block the merge`;
}

export type PageActions = {
  approve: boolean;
  unapprove: boolean;
  merge: boolean;
  requestChanges: boolean;
  markReady: boolean;
  markDraft: boolean;
  rebase: boolean;
  close: boolean;
  reopen: boolean;
  retryPipeline: boolean;
  retryJob: boolean;
  comment: boolean;
  reply: boolean;
  resolve: boolean;
  edit: { assignees: boolean; reviewers: boolean; labels: boolean };
};

/** Which buttons the page shows, from the forge's supported actions, the MR state and who you are. */
export function pageActions(
  row: Pick<MrRow, "state" | "draft" | "author" | "approved_by" | "pipeline">,
  supported: MrActionKind[],
  me: string | null,
  paused: boolean,
): PageActions {
  const can = (k: MrActionKind) => !paused && supported.includes(k);
  const open = row.state === "opened";
  const mine = !!me && me === row.author;
  const approvedByMe = !!me && row.approved_by.includes(me);
  const failed = row.pipeline?.status === "failed" || row.pipeline?.status === "canceled";
  return {
    approve: open && !row.draft && !mine && !approvedByMe && can("approve"),
    unapprove: open && approvedByMe && can("unapprove"),
    merge: open && !row.draft && can("merge"),
    requestChanges: open && !mine && can("request_changes"),
    markReady: open && row.draft && can("set_draft"),
    markDraft: open && !row.draft && can("set_draft"),
    rebase: open && can("rebase"),
    close: open && can("close"),
    reopen: row.state === "closed" && can("reopen"),
    retryPipeline: open && failed && can("retry_pipeline"),
    retryJob: open && can("retry_job"),
    comment: can("comment"),
    reply: can("reply"),
    resolve: can("resolve"),
    edit: { assignees: open && can("set_assignees"), reviewers: open && can("set_reviewers"), labels: open && can("set_labels") },
  };
}

/** Commits newer than Warden's last review, and whether that review's commit is in the list. */
export function commitMarks(commits: ForgeCommit[], lastReviewedSha: string | null): { fresh: Set<string>; reviewedFound: boolean } {
  const fresh = new Set<string>();
  if (!lastReviewedSha) return { fresh, reviewedFound: false };
  const idx = commits.findIndex((c) => c.sha === lastReviewedSha || c.sha.startsWith(lastReviewedSha) || lastReviewedSha.startsWith(c.sha));
  if (idx < 0) return { fresh, reviewedFound: false };
  commits.slice(0, idx).forEach((c) => fresh.add(c.sha));
  return { fresh, reviewedFound: true };
}

/** Threads to show (people's threads only), unresolved first. */
export function sortThreads(ds: ForgeDiscussion[], unresolvedOnly: boolean): ForgeDiscussion[] {
  const people = ds.filter((d) => d.notes.length > 0);
  const shown = unresolvedOnly ? people.filter((d) => d.resolvable && !d.resolved) : people;
  return [...shown].sort((a, b) => {
    const ua = a.resolvable && !a.resolved ? 0 : 1;
    const ub = b.resolvable && !b.resolved ? 0 : 1;
    if (ua !== ub) return ua - ub;
    return (b.notes[b.notes.length - 1]?.created_at ?? "").localeCompare(a.notes[a.notes.length - 1]?.created_at ?? "");
  });
}

export function unresolvedCount(ds: ForgeDiscussion[]): number {
  return ds.filter((d) => d.resolvable && !d.resolved).length;
}

const EVENT_VERB: Record<MrEvent["kind"], string> = {
  opened: "opened the MR",
  pushed: "pushed",
  commented: "commented",
  review_requested: "asked for a review",
  assigned: "assigned",
  approved: "approved",
  unapproved: "withdrew approval",
  changes_requested: "requested changes",
  reviewed: "reviewed",
  marked_draft: "marked it as draft",
  marked_ready: "marked it ready",
  merged: "merged",
  closed: "closed",
  reopened: "reopened",
  stage: "moved",
};

/** One line for the Activity tab. */
export function eventText(e: Pick<MrEvent, "kind" | "actor" | "detail" | "source">): string {
  if (e.kind === "stage") {
    const [from, to] = e.detail.split(">") as [MrStage | undefined, MrStage | undefined];
    const name = (s?: string) => (s && isStage(s) ? stageLabel(s) : s || "?");
    return `Stage: ${name(from)} → ${name(to)}`;
  }
  const who = e.actor || (e.source === "warden" ? "Warden" : "Someone");
  const verb = EVENT_VERB[e.kind];
  if ((e.kind === "review_requested" || e.kind === "assigned") && e.detail) return `${who} ${verb}: ${e.detail}`;
  if (e.kind === "pushed" && e.detail) return `${who} pushed ${e.detail}`;
  return `${who} ${verb}`;
}

const STAGE_SET = new Set(["draft", "needs_review", "changes_requested", "approved", "ready", "merged", "closed"]);
function isStage(s: string): s is MrStage {
  return STAGE_SET.has(s);
}

/** Splits a comma / space separated list typed by the user ("@ravi, meera") into usernames. */
export function parseNames(input: string): string[] {
  return [...new Set(input.split(/[\s,]+/).map((s) => s.trim().replace(/^@/, "")).filter(Boolean))];
}

/** Labels may contain spaces, so they split on commas only. */
export function parseLabels(input: string): string[] {
  return [...new Set(input.split(",").map((s) => s.trim()).filter(Boolean))];
}

/** Note text without the hidden markers Warden and bots leave (`<!-- warden ... -->`). */
export function noteText(body: string): string {
  return body.replace(/<!--[\s\S]*?-->/g, "").trim();
}
