// Mock MR workspace for the browser build and tests: people, stages, events, live MR tabs,
// actions, timeline and people stats. Stage rules are a short port of warden-core `stage.rs`
// (enough for sample data; the real rules and their tests live in Rust).
import type { Blocker } from "@/bindings/Blocker";
import type { FileDiff } from "@/bindings/FileDiff";
import type { ForgeCommit } from "@/bindings/ForgeCommit";
import type { ForgeDiscussion } from "@/bindings/ForgeDiscussion";
import type { ForgePipelineDetail } from "@/bindings/ForgePipelineDetail";
import type { MergeRequest } from "@/bindings/MergeRequest";
import type { MrAction } from "@/bindings/MrAction";
import type { MrActionKind } from "@/bindings/MrActionKind";
import type { MrEvent } from "@/bindings/MrEvent";
import type { MrEventKind } from "@/bindings/MrEventKind";
import type { MrRow } from "@/bindings/MrRow";
import type { MrStage } from "@/bindings/MrStage";
import type { PersonStats } from "@/bindings/PersonStats";
import type { StageInfo } from "@/bindings/StageInfo";
import type { TimelineRow } from "@/bindings/TimelineRow";
import type { TimelineSegment } from "@/bindings/TimelineSegment";
import type { TurnReason } from "@/bindings/TurnReason";
import { MR_WORKSPACE_DEFAULTS, makeFile, makeHunk } from "./mock-data";

/** The mock's forge account ("you"). */
export const MOCK_ME = "vinay";

const DAY = 86_400_000;
const HOUR = 3_600_000;
const isoAt = (now: number, msAgo: number) => new Date(now - msAgo).toISOString();

export const GITLAB_ACTIONS: MrActionKind[] = [
  "comment", "reply", "resolve", "approve", "unapprove", "request_changes", "set_assignees", "set_reviewers",
  "set_labels", "set_draft", "close", "reopen", "rebase", "retry_pipeline", "retry_job", "merge", "auto_merge",
];

// ---- stage rules (port of stage.rs, simplified) ---------------------------------------------

export function mockStageInfo(mr: MergeRequest, events: MrEvent[], requireWarden: boolean): StageInfo {
  if (mr.state === "merged") return { stage: "merged", waiting_role: "nobody", waiting_on: [], blockers: [] };
  if (mr.state === "closed") return { stage: "closed", waiting_role: "nobody", waiting_on: [], blockers: [] };
  const blockers: Blocker[] = [];
  const status = mr.merge_status.toLowerCase();
  const wardenCovers = !!mr.last_reviewed_sha && mr.last_reviewed_sha === mr.head_sha;
  if (mr.draft) blockers.push({ kind: "draft" });
  const lastPush = events.filter((e) => e.kind === "pushed").map((e) => e.at).sort().pop();
  const lastCr = events.filter((e) => e.kind === "changes_requested").map((e) => e.at).sort().pop();
  const by = lastPush && lastCr && lastPush > lastCr ? [] : mr.reviewers.filter((r) => r.state === "changes_requested").map((r) => r.username);
  if (wardenCovers && mr.labels.includes("warden::changes-requested")) by.push("warden");
  if (by.length) blockers.push({ kind: "changes_requested", by });
  const approved = mr.approvals_required > 0 ? mr.approvals_left === 0 : mr.approved_by.length > 0;
  if (!approved) blockers.push({ kind: "needs_approval", left: Math.max(1, mr.approvals_left) });
  const p = mr.pipeline?.status;
  if (p === "failed" || p === "canceled" || (status === "ci_must_pass" && p !== "running" && p !== "pending")) blockers.push({ kind: "ci_failed" });
  if (mr.has_conflicts) blockers.push({ kind: "conflicts" });
  if ((mr.unresolved_threads ?? 0) > 0) blockers.push({ kind: "unresolved_threads", count: mr.unresolved_threads! });
  if (p === "running" || p === "pending") blockers.push({ kind: "ci_running" });
  if (requireWarden && !wardenCovers) blockers.push({ kind: "not_reviewed_by_warden" });

  const has = (k: Blocker["kind"]) => blockers.some((b) => b.kind === k);
  const author = [mr.author];
  if (has("draft")) return { stage: "draft", waiting_role: "author", waiting_on: author, blockers };
  if (has("changes_requested")) return { stage: "changes_requested", waiting_role: "author", waiting_on: author, blockers };
  if (has("needs_approval")) {
    const pending = mr.reviewers.filter((r) => r.state === "pending" || r.state === "commented").map((r) => r.username);
    return { stage: "needs_review", waiting_role: "reviewers", waiting_on: pending, blockers };
  }
  const first = blockers[0];
  if (first) {
    if (first.kind === "ci_running") return { stage: "approved", waiting_role: "ci", waiting_on: [], blockers };
    if (first.kind === "not_reviewed_by_warden") return { stage: "approved", waiting_role: "warden", waiting_on: [], blockers };
    return { stage: "approved", waiting_role: "author", waiting_on: author, blockers };
  }
  return { stage: "ready", waiting_role: "merger", waiting_on: mr.assignees.length ? [...mr.assignees] : author, blockers };
}

export function mockTurnReason(mr: MergeRequest, info: StageInfo, me: string): TurnReason | null {
  if (!me || mr.state !== "opened") return null;
  const isAuthor = mr.author.toLowerCase() === me.toLowerCase();
  const waiting = info.waiting_on.some((w) => w.toLowerCase() === me.toLowerCase());
  const ciFailed = info.blockers.some((b) => b.kind === "ci_failed");
  switch (info.stage) {
    case "draft":
    case "merged":
    case "closed":
      return null;
    case "needs_review":
      if (waiting && !isAuthor) return "review_requested";
      break;
    case "changes_requested":
      if (isAuthor) return "changes_requested";
      break;
    case "ready":
      if (waiting) return "ready_to_merge";
      break;
  }
  if (isAuthor && ciFailed) return "ci_failed";
  if (info.stage === "approved" && isAuthor && waiting) return "blocked";
  return null;
}

// ---- sample data ----------------------------------------------------------------------------

type Ev = [kind: MrEventKind, actor: string, hoursAgo: number, detail?: string];

/** Adds people, dates, pipelines and events to the seed MRs, plus four teammates' MRs. */
export function seedWorkspace(mrs: MergeRequest[], now: number): Record<number, MrEvent[]> {
  const events: Record<number, MrEvent[]> = {};
  let evId = 1;
  const addEvents = (mrId: number, list: Ev[]) => {
    events[mrId] = list
      .map(([kind, actor, h, detail]) => ({ id: evId++, mr_id: mrId, kind, actor, at: isoAt(now, h * HOUR), detail: detail ?? "", source: kind === "stage" ? "warden" : "forge" }))
      .sort((a, b) => a.at.localeCompare(b.at));
  };
  const patch = (id: number, p: Partial<MergeRequest>) => {
    const m = mrs.find((x) => x.id === id);
    if (m) Object.assign(m, p);
  };
  const pipe = (m: MergeRequest | undefined, status: "success" | "failed" | "running") =>
    m ? { status, sha: m.head_sha, web_url: `${m.web_url}/pipelines` } : null;
  const byId = (id: number) => mrs.find((x) => x.id === id);

  // !31: yours, Meera asked for changes; Warden reviewed the head.
  patch(1, {
    created_at: isoAt(now, 4 * DAY), assignees: [MOCK_ME],
    reviewers: [{ username: "meera", state: "changes_requested" }, { username: "tom", state: "pending" }],
    approvals_required: 1, approvals_left: 1, merge_status: "not_approved", has_conflicts: false, unresolved_threads: 2,
    pipeline: pipe(byId(1), "success"), notes_count: 6, stage: "changes_requested", stage_since: isoAt(now, 30 * HOUR),
  });
  addEvents(1, [["opened", MOCK_ME, 96], ["review_requested", MOCK_ME, 95, "meera, tom"], ["stage", "", 95, "draft>needs_review"], ["commented", "meera", 31, "The linker should check import permissions first."], ["changes_requested", "meera", 30], ["stage", "", 30, "needs_review>changes_requested"]]);
  // !29: yours, waiting on Tom; Warden still reviewing.
  patch(2, {
    created_at: isoAt(now, 2 * DAY), assignees: [MOCK_ME], reviewers: [{ username: "tom", state: "pending" }],
    approvals_left: 1, approvals_required: 1, merge_status: "not_approved", has_conflicts: false, unresolved_threads: 0,
    pipeline: pipe(byId(2), "running"), notes_count: 1, stage: "needs_review", stage_since: isoAt(now, 47 * HOUR),
  });
  addEvents(2, [["opened", MOCK_ME, 48], ["review_requested", MOCK_ME, 47, "tom"], ["stage", "", 47, "draft>needs_review"], ["pushed", MOCK_ME, 1, "added 1 commit"]]);
  // !28: yours, pipeline failed, Lena approved.
  patch(3, {
    created_at: isoAt(now, 3 * DAY), assignees: [MOCK_ME], reviewers: [{ username: "lena", state: "approved" }],
    approved_by: ["lena"], merge_status: "ci_must_pass", has_conflicts: false, unresolved_threads: 0,
    pipeline: pipe(byId(3), "failed"), notes_count: 3, stage: "approved", stage_since: isoAt(now, 20 * HOUR),
  });
  addEvents(3, [["opened", MOCK_ME, 72], ["stage", "", 70, "draft>needs_review"], ["approved", "lena", 20], ["stage", "", 20, "needs_review>approved"], ["pushed", MOCK_ME, 3, "added 2 commits"]]);
  // !27: yours, approved and green: ready to merge.
  patch(4, {
    created_at: isoAt(now, 5 * DAY), assignees: [MOCK_ME], reviewers: [{ username: "meera", state: "approved" }],
    approved_by: ["meera"], merge_status: "mergeable", has_conflicts: false, unresolved_threads: 0,
    pipeline: pipe(byId(4), "success"), notes_count: 4, stage: "ready", stage_since: isoAt(now, 6 * HOUR),
  });
  addEvents(4, [["opened", MOCK_ME, 120], ["stage", "", 118, "draft>needs_review"], ["changes_requested", "meera", 70], ["stage", "", 70, "needs_review>changes_requested"], ["pushed", MOCK_ME, 30, "added 1 commit"], ["stage", "", 30, "changes_requested>needs_review"], ["approved", "meera", 6], ["stage", "", 6, "needs_review>ready"]]);
  // !26: your draft.
  patch(5, { created_at: isoAt(now, 9 * DAY), merge_status: "draft_status", stage: "draft", stage_since: isoAt(now, 9 * DAY) });
  addEvents(5, [["opened", MOCK_ME, 216], ["marked_draft", MOCK_ME, 216]]);

  const team = (id: number, project_id: number, iid: number, title: string, author: string, branch: string, p: Partial<MergeRequest>, list: Ev[]) => {
    const head = `${id}`.padStart(2, "0").repeat(20);
    const remote = { 1: "entries/entries_crm", 2: "entries/entries_platform", 3: "entries/entries_desk", 4: "entries/entries_project" }[project_id];
    mrs.push({
      ...MR_WORKSPACE_DEFAULTS,
      id, project_id, iid, title, description: "", author, source_branch: branch, target_branch: "develop",
      web_url: `https://gitlab.com/${remote}/-/merge_requests/${iid}`, draft: false, labels: [], head_sha: head, base_sha: "b".repeat(40),
      start_sha: "b".repeat(40), last_reviewed_sha: head, additions: 120, deletions: 14, state: "opened", updated_at: isoAt(now, list[list.length - 1][2] * HOUR),
      ...p,
    });
    addEvents(id, list);
  };
  team(50, 3, 24, "fix(desk): retry failed webhook deliveries", "ravi", "fix/webhook-retry", {
    created_at: isoAt(now, 6 * DAY), assignees: ["ravi"], reviewers: [{ username: MOCK_ME, state: "pending" }, { username: "meera", state: "commented" }],
    approvals_required: 1, approvals_left: 1, merge_status: "not_approved", has_conflicts: false, unresolved_threads: 1, labels: ["webhooks"],
    pipeline: { status: "success", sha: "50".repeat(20), web_url: "" }, notes_count: 3, stage: "needs_review", stage_since: isoAt(now, 2 * DAY), additions: 184, deletions: 22,
  }, [["opened", "ravi", 144], ["review_requested", "ravi", 143, `${MOCK_ME}, meera`], ["stage", "", 143, "draft>needs_review"], ["commented", "meera", 50, "Should the backoff cap at 10 minutes?"], ["pushed", "ravi", 48, "added 2 commits"]]);
  team(51, 4, 25, "feat(projects): gantt export", "meera", "feat/gantt-export", {
    created_at: isoAt(now, 8 * DAY), assignees: ["meera"], reviewers: [{ username: MOCK_ME, state: "approved" }, { username: "tom", state: "approved" }],
    approved_by: [MOCK_ME, "tom"], merge_status: "ci_must_pass", has_conflicts: false, unresolved_threads: 0,
    pipeline: { status: "failed", sha: "51".repeat(20), web_url: "" }, notes_count: 5, stage: "approved", stage_since: isoAt(now, 3 * DAY),
  }, [["opened", "meera", 192], ["stage", "", 190, "draft>needs_review"], ["changes_requested", "tom", 150], ["stage", "", 150, "needs_review>changes_requested"], ["pushed", "meera", 100], ["stage", "", 100, "changes_requested>needs_review"], ["approved", MOCK_ME, 72], ["approved", "tom", 72], ["stage", "", 72, "needs_review>approved"]]);
  team(52, 2, 19, "fix(platform): plan downgrade emails", "asha", "fix/downgrade-mails", {
    created_at: isoAt(now, 2 * DAY), assignees: ["asha"], reviewers: [{ username: "lena", state: "approved" }],
    approved_by: ["lena"], merge_status: "mergeable", has_conflicts: false, unresolved_threads: 0,
    pipeline: { status: "success", sha: "52".repeat(20), web_url: "" }, notes_count: 2, stage: "ready", stage_since: isoAt(now, 5 * HOUR), labels: ["billing"],
  }, [["opened", "asha", 48], ["stage", "", 47, "draft>needs_review"], ["approved", "lena", 5], ["stage", "", 5, "needs_review>ready"]]);
  team(53, 4, 23, "Draft: spike queue workers for cron jobs", "tom", "spike/queues", {
    created_at: isoAt(now, 10 * DAY), draft: true, approvals_required: 1, approvals_left: 1, merge_status: "draft_status", stage: "draft", stage_since: isoAt(now, 10 * DAY), last_reviewed_sha: null,
  }, [["opened", "tom", 240], ["marked_draft", "tom", 240]]);

  // Merged history: open for 1–3 days before merging.
  // Spread over the month so "since yesterday / 7 / 30 days" show different sets.
  const MERGED_DAYS_AGO = [0.2, 0.7, 1.4, 2.5, 4, 6, 9, 13, 19, 26];
  mrs.filter((x) => x.state === "merged").forEach((m, i) => {
    m.updated_at = new Date(now - MERGED_DAYS_AGO[i % MERGED_DAYS_AGO.length] * DAY).toISOString();
  });
  for (const m of mrs.filter((x) => x.state === "merged")) {
    const merged = Date.parse(m.updated_at) || now - DAY;
    const openMs = (1 + (m.id % 3)) * DAY + (m.id % 5) * 4 * HOUR;
    m.merged_at = new Date(merged).toISOString();
    m.created_at = new Date(merged - openMs).toISOString();
    m.merged_by = m.id % 2 ? "meera" : MOCK_ME;
    m.reviewers = [{ username: m.id % 2 ? "meera" : "tom", state: "approved" }];
    m.approved_by = [m.reviewers[0].username];
    m.stage_since = m.merged_at;
    addEvents(m.id, [
      ["opened", m.author, (now - Date.parse(m.created_at)) / HOUR],
      ["stage", "", (now - Date.parse(m.created_at)) / HOUR - 1, "draft>needs_review"],
      ["approved", m.reviewers[0].username, (now - merged) / HOUR + 2],
      ["stage", "", (now - merged) / HOUR + 2, "needs_review>ready"],
      ["merged", m.merged_by!, (now - merged) / HOUR],
    ]);
  }
  return events;
}

// ---- live MR tabs ---------------------------------------------------------------------------

export function mockDiscussions(mr: MergeRequest, now: number): ForgeDiscussion[] {
  const at = (h: number) => isoAt(now, h * HOUR);
  const reviewer = mr.reviewers[0]?.username ?? "meera";
  const out: ForgeDiscussion[] = [];
  if ((mr.unresolved_threads ?? 0) > 0) {
    out.push({
      id: `d-${mr.id}-1`, resolved: false, resolvable: true,
      notes: [
        { id: `${mr.id}01`, author: reviewer, body: "Should this cap at 10 minutes? After 8 attempts it sleeps for over an hour.", path: "src/worker.py", line: 88, created_at: at(50) },
        { id: `${mr.id}02`, author: mr.author, body: "Agreed, pushing a cap.", path: "src/worker.py", line: 88, created_at: at(30) },
      ],
    });
  }
  if ((mr.unresolved_threads ?? 0) > 1) {
    out.push({ id: `d-${mr.id}-2`, resolved: false, resolvable: true, notes: [{ id: `${mr.id}03`, author: reviewer, body: "Please add a test for the empty case.", path: null, line: null, created_at: at(29) }] });
  }
  out.push({
    id: `d-${mr.id}-3`, resolved: true, resolvable: true,
    notes: [{ id: `${mr.id}04`, author: "warden-bot", body: "**Major** · Log line includes the full payload.\n\n<!-- warden -->", path: "src/worker.py", line: 131, created_at: at(70) }],
  });
  out.push({ id: `d-${mr.id}-4`, resolved: false, resolvable: false, notes: [{ id: `${mr.id}05`, author: mr.author, body: "Ready for another look.", path: null, line: null, created_at: at(28) }] });
  return out;
}

export function mockCommits(mr: MergeRequest, now: number): ForgeCommit[] {
  const titles = ["Address review comments", "Add tests", "Handle the empty case", mr.title.replace(/^Draft: /, "")];
  return titles.map((t, i) => ({
    sha: i === 0 ? mr.head_sha : `${mr.id}${i}`.padEnd(40, "a"),
    title: t,
    author: mr.author,
    at: isoAt(now, (i * 20 + 1) * HOUR),
  }));
}

export function mockChanges(mr: MergeRequest, runFiles: FileDiff[] | undefined): FileDiff[] {
  if (runFiles?.length) return runFiles;
  return [
    makeFile("src/worker.py", [makeHunk(84, 84, "def deliver(job):", [" def deliver(job):", "-    send(job)", "+    delay = BASE_DELAY", "+    for attempt in range(MAX_ATTEMPTS):", "+        delay = min(delay * 2, MAX_DELAY)", "     return True"])]),
    makeFile("tests/test_worker.py", [makeHunk(1, 1, "", ["+def test_backoff_caps():", "+    assert next_delay(9) == MAX_DELAY"])]),
  ];
}

export function mockPipeline(mr: MergeRequest): ForgePipelineDetail | null {
  if (!mr.pipeline) return null;
  const failed = mr.pipeline.status === "failed";
  const running = mr.pipeline.status === "running";
  return {
    id: `9${mr.id}`,
    status: mr.pipeline.status,
    sha: mr.head_sha,
    web_url: mr.pipeline.web_url,
    jobs: [
      { id: `${mr.id}1`, name: "compile", stage: "build", status: "success", web_url: "", duration_secs: 74, allow_failure: false },
      { id: `${mr.id}2`, name: "test:unit", stage: "test", status: running ? "running" : "success", web_url: "", duration_secs: running ? null : 131, allow_failure: false },
      { id: `${mr.id}3`, name: "test:integration", stage: "test", status: failed ? "failed" : running ? "pending" : "success", web_url: "", duration_secs: failed ? 212 : null, allow_failure: false },
      { id: `${mr.id}4`, name: "lint", stage: "test", status: "success", web_url: "", duration_secs: 22, allow_failure: true },
      { id: `${mr.id}5`, name: "deploy:staging", stage: "deploy", status: "manual", web_url: "", duration_secs: null, allow_failure: false },
    ],
  };
}

export function mockJobLog(jobName: string, failed: boolean): string {
  return failed
    ? ["$ pytest tests/integration -q", "....F..", "FAILED tests/integration/test_worker.py::test_caps_backoff", "E   assert 640 <= 600", "1 failed, 6 passed in 12.4s", "ERROR: Job failed: exit code 1"].join("\n")
    : [`$ run ${jobName}`, "all checks passed", "Job succeeded"].join("\n");
}

// ---- actions ----------------------------------------------------------------------------------

/** Applies an action to the mock MR; returns the event to record (if any). */
export function applyMockAction(mr: MergeRequest, a: MrAction, me: string, nowIso: string, discussions: ForgeDiscussion[]): { kind: MrEventKind; detail: string } | null {
  switch (a.type) {
    case "comment":
      if (!a.body.trim()) throw new Error("the comment is empty");
      discussions.push({ id: `d-${mr.id}-${discussions.length + 10}`, resolved: false, resolvable: false, notes: [{ id: `${Date.now()}`, author: me, body: a.body, path: null, line: null, created_at: nowIso }] });
      mr.notes_count += 1;
      return { kind: "commented", detail: a.body.slice(0, 140) };
    case "reply": {
      if (!a.body.trim()) throw new Error("the comment is empty");
      const d = discussions.find((x) => x.id === a.discussion_id);
      if (!d) throw new Error("thread not found");
      d.notes.push({ id: `${Date.now()}`, author: me, body: a.body, path: d.notes[0]?.path ?? null, line: d.notes[0]?.line ?? null, created_at: nowIso });
      mr.notes_count += 1;
      return { kind: "commented", detail: a.body.slice(0, 140) };
    }
    case "resolve": {
      const d = discussions.find((x) => x.id === a.discussion_id);
      if (!d) throw new Error("thread not found");
      d.resolved = a.resolved;
      mr.unresolved_threads = discussions.filter((x) => x.resolvable && !x.resolved).length;
      return null;
    }
    case "approve":
      if (!mr.approved_by.includes(me)) mr.approved_by.push(me);
      setReviewer(mr, me, "approved");
      mr.approvals_left = Math.max(0, mr.approvals_left - 1);
      return { kind: "approved", detail: "" };
    case "unapprove":
      mr.approved_by = mr.approved_by.filter((u) => u !== me);
      setReviewer(mr, me, "pending");
      if (mr.approvals_required > 0) mr.approvals_left = Math.min(mr.approvals_required, mr.approvals_left + 1);
      return { kind: "unapproved", detail: "" };
    case "request_changes":
      mr.approved_by = mr.approved_by.filter((u) => u !== me);
      setReviewer(mr, me, "changes_requested");
      return { kind: "changes_requested", detail: a.body.slice(0, 140) };
    case "set_assignees":
      mr.assignees = clean(a.usernames);
      return { kind: "assigned", detail: mr.assignees.join(", ") };
    case "set_reviewers": {
      const want = clean(a.usernames);
      mr.reviewers = want.map((u) => mr.reviewers.find((r) => r.username === u) ?? { username: u, state: "pending" });
      return { kind: "review_requested", detail: want.join(", ") };
    }
    case "set_labels":
      mr.labels = clean(a.labels);
      return null;
    case "set_draft":
      mr.draft = a.draft;
      mr.title = a.draft ? `Draft: ${mr.title.replace(/^Draft:\s*/i, "")}` : mr.title.replace(/^Draft:\s*/i, "");
      mr.merge_status = a.draft ? "draft_status" : mr.merge_status === "draft_status" ? "not_approved" : mr.merge_status;
      return { kind: a.draft ? "marked_draft" : "marked_ready", detail: "" };
    case "close":
      mr.state = "closed";
      mr.closed_at = nowIso;
      return { kind: "closed", detail: "" };
    case "reopen":
      mr.state = "opened";
      mr.closed_at = null;
      return { kind: "reopened", detail: "" };
    case "rebase":
      mr.has_conflicts = false;
      if (mr.merge_status === "need_rebase") mr.merge_status = "mergeable";
      return { kind: "pushed", detail: "rebased" };
    case "retry_pipeline":
    case "retry_job":
      if (mr.pipeline) mr.pipeline = { ...mr.pipeline, status: "running" };
      return null;
    case "merge":
      if (a.when_pipeline_succeeds) return null;
      mr.state = "merged";
      mr.merged_at = nowIso;
      mr.merged_by = me;
      return { kind: "merged", detail: a.squash ? "squashed" : "" };
  }
}

function setReviewer(mr: MergeRequest, who: string, state: MergeRequest["reviewers"][number]["state"]) {
  const r = mr.reviewers.find((x) => x.username === who);
  if (r) r.state = state;
  else mr.reviewers.push({ username: who, state });
}

function clean(list: string[]): string[] {
  return [...new Set(list.map((s) => s.trim().replace(/^@/, "")).filter(Boolean))];
}

// ---- timeline and people (port of workspace.rs, simplified) ----------------------------------

export function mockTimeline(rows: { mr: MergeRequest; project: string; events: MrEvent[] }[], days: number, now: number): TimelineRow[] {
  const winStart = now - days * DAY;
  const out: TimelineRow[] = [];
  for (const { mr, project, events } of rows) {
    const start = Date.parse(mr.created_at) || now;
    const endedIso = mr.state === "merged" ? mr.merged_at : mr.state === "closed" ? mr.closed_at : null;
    const end = endedIso ? Date.parse(endedIso) : now;
    if (end < winStart) continue;
    const trans = events
      .filter((e) => e.kind === "stage" && e.detail.includes(">"))
      .map((e) => ({ at: Math.min(Math.max(Date.parse(e.at), start), end), from: e.detail.split(">")[0] as MrStage, to: e.detail.split(">")[1] as MrStage }))
      .sort((a, b) => a.at - b.at);
    const spans: { at: number; stage: MrStage }[] = trans.length
      ? [{ at: start, stage: trans[0].from }, ...trans.map((t) => ({ at: t.at, stage: t.to }))]
      : [{ at: start, stage: mr.stage }];
    const segments: TimelineSegment[] = [];
    spans.forEach((s, i) => {
      if (s.stage === "merged" || s.stage === "closed") return;
      const to = i + 1 < spans.length ? spans[i + 1].at : end;
      const from = Math.max(s.at, winStart);
      if (to <= from) return;
      const last = segments[segments.length - 1];
      if (last && last.stage === s.stage) last.to = new Date(to).toISOString();
      else segments.push({ stage: s.stage, from: new Date(from).toISOString(), to: new Date(to).toISOString() });
    });
    const lastAct = Math.max(start, ...events.map((e) => Date.parse(e.at)));
    out.push({
      mr_id: mr.id, project_id: mr.project_id, project_name: project, iid: Number(mr.iid), title: mr.title, author: mr.author,
      assignees: mr.assignees, state: mr.state, stage: mr.stage, created_at: new Date(start).toISOString(), ended_at: endedIso ?? null,
      open_days: round1((end - start) / DAY), idle_days: endedIso ? 0 : round1((now - lastAct) / DAY),
      stage_days: endedIso ? 0 : round1((now - (Date.parse(mr.stage_since ?? "") || start)) / DAY),
      segments,
      marks: events.filter((e) => ["pushed", "approved", "changes_requested", "reviewed", "commented"].includes(e.kind) && Date.parse(e.at) >= winStart).map((e) => ({ kind: e.kind, at: e.at, actor: e.actor })),
      partial: false,
    });
  }
  return out.sort((a, b) => Number(b.ended_at == null) - Number(a.ended_at == null) || b.created_at.localeCompare(a.created_at));
}

export function mockPeople(rows: MrRow[], days: number, now: number): PersonStats[] {
  const winStart = now - days * DAY;
  const acc = new Map<string, PersonStats & { hours: number[] }>();
  const get = (n: string) => {
    const k = n.toLowerCase();
    if (!acc.has(k)) acc.set(k, { username: n, authored_open: 0, assigned_open: 0, reviewing_open: 0, waiting_on_them: [], oldest_wait_since: null, merged: 0, median_merge_hours: null, hours: [] });
    return acc.get(k)!;
  };
  for (const r of rows) {
    if (r.state === "opened") {
      get(r.author).authored_open++;
      r.assignees.forEach((a) => get(a).assigned_open++);
      r.reviewers.filter((x) => x.state !== "approved").forEach((x) => get(x.username).reviewing_open++);
      if (r.stage_info.stage !== "draft")
        r.stage_info.waiting_on.forEach((w) => get(w).waiting_on_them.push({ mr_id: r.id, iid: Number(r.iid), title: r.title, project_name: r.project_name, since: r.stage_since }));
    } else if (r.state === "merged" && r.merged_at && Date.parse(r.merged_at) >= winStart && r.created_at) {
      get(r.author).hours.push((Date.parse(r.merged_at) - Date.parse(r.created_at)) / HOUR);
    }
  }
  return [...acc.values()]
    .map(({ hours, ...p }) => {
      const h = [...hours].sort((a, b) => a - b);
      const median = h.length ? (h.length % 2 ? h[(h.length - 1) / 2] : (h[h.length / 2 - 1] + h[h.length / 2]) / 2) : null;
      p.waiting_on_them.sort((a, b) => (a.since ?? "").localeCompare(b.since ?? ""));
      return { ...p, merged: h.length, median_merge_hours: median == null ? null : round1(median), oldest_wait_since: p.waiting_on_them[0]?.since ?? null };
    })
    .sort((a, b) => b.waiting_on_them.length - a.waiting_on_them.length || b.authored_open - a.authored_open || a.username.localeCompare(b.username));
}

const round1 = (n: number) => Math.round(n * 10) / 10;
