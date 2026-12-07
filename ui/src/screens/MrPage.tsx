// MR page: everything about one merge request without leaving Warden — merge checklist, threads,
// changes, commits, pipeline, Warden's review and the activity history, with the forge actions.
import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  ChevronDown,
  CircleDashed,
  ExternalLink,
  GitMerge,
  HelpCircle,
  Loader2,
  MessageSquare,
  Pencil,
  RotateCw,
  X,
} from "lucide-react";

import type { FileDiff } from "@/bindings/FileDiff";
import type { ForgeDiscussion } from "@/bindings/ForgeDiscussion";
import type { ForgeJob } from "@/bindings/ForgeJob";
import type { MrAction } from "@/bindings/MrAction";
import type { MrPage } from "@/bindings/MrPage";
import type { MrRow } from "@/bindings/MrRow";
import { DiffView } from "@/components/diff-view";
import { Dot } from "@/components/inbox/bits";
import { shortRelative } from "@/components/inbox/inbox-logic";
import { MrPreview } from "@/components/inbox/mr-preview";
import { EmptyState, ErrorBox, Loading, RichText } from "@/components/layout";
import { takeQueuedMrAction, useMrActionRunner } from "@/components/mr/actions";
import {
  checklistSummary,
  commitMarks,
  eventText,
  mergeChecklist,
  noteText,
  pageActions,
  parseLabels,
  parseNames,
  sortThreads,
  unresolvedCount,
  type CheckState,
  type PageActions,
} from "@/components/mr/page-logic";
import { Avatar, StageChip, ageShort, blockerText, pipelineDot, pipelineTone, rowStage, waitingText } from "@/components/mr/stage";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { filePath, fileStats, formatCount } from "@/lib/format";
import { useNav, type MrTab } from "@/lib/nav";
import {
  useMrAction,
  useMrChanges,
  useMrCommits,
  useMrDiscussions,
  useMrJobLog,
  useMrPage,
  useMrPipeline,
  useRefreshMr,
  useRun,
  useSettings,
  useStartReview,
} from "@/lib/queries";
import { cn } from "@/lib/utils";

const TABS: { id: MrTab; label: string; key: string }[] = [
  { id: "overview", label: "Overview", key: "1" },
  { id: "conversation", label: "Conversation", key: "2" },
  { id: "changes", label: "Changes", key: "3" },
  { id: "commits", label: "Commits", key: "4" },
  { id: "pipeline", label: "Pipeline", key: "5" },
  { id: "warden", label: "Warden review", key: "6" },
  { id: "activity", label: "Activity", key: "7" },
];

export function MrPageScreen({ mrId, tab }: { mrId: number; tab?: MrTab }) {
  const page = useMrPage(mrId);
  const refresh = useRefreshMr();
  const refreshRef = useRef(refresh.mutate);
  refreshRef.current = refresh.mutate;

  // Re-read the MR from the forge each time the page opens; the stored copy shows meanwhile.
  useEffect(() => {
    refreshRef.current(mrId);
  }, [mrId]);

  if (page.isLoading) return <Loading label="Loading merge request…" />;
  if (page.error) return <ErrorBox error={page.error} />;
  if (!page.data) return null;
  return <MrPageBody page={page.data} initialTab={tab} refreshing={refresh.isPending} onRefresh={() => refresh.mutate(mrId)} refreshError={refresh.error} />;
}

function MrPageBody({
  page,
  initialTab,
  refreshing,
  onRefresh,
  refreshError,
}: {
  page: MrPage;
  initialTab?: MrTab;
  refreshing: boolean;
  onRefresh: () => void;
  refreshError: unknown;
}) {
  const { navigate } = useNav();
  const row = page.row;
  const [tab, setTab] = useState<MrTab>(initialTab ?? "overview");
  useEffect(() => {
    if (initialTab) setTab(initialTab);
  }, [initialTab, row.id]);

  const acts = useMemo(() => pageActions(row, page.actions, page.me, page.paused), [row, page.actions, page.me, page.paused]);
  const runner = useMrActionRunner(row);
  const stage = rowStage(row);
  const forgeName = page.forge === "github" ? "GitHub" : "GitLab";

  // An action picked in the command palette ("Approve !31") runs here, through the confirm step.
  const requestRef = useRef(runner.request);
  requestRef.current = runner.request;
  useEffect(() => {
    const a = takeQueuedMrAction(row.id);
    if (a) requestRef.current(a);
  }, [row.id]);

  // Number keys switch tabs; A approves, M merges (both confirm first).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.closest("input, textarea, select, [contenteditable=true]") || t.closest("[role=dialog]"))) return;
      const hit = TABS.find((x) => x.key === e.key);
      if (hit) {
        e.preventDefault();
        setTab(hit.id);
      } else if (e.key === "a" && acts.approve) {
        e.preventDefault();
        runner.request({ type: "approve" });
      } else if (e.key === "m" && acts.merge) {
        e.preventDefault();
        runner.request({ type: "merge", squash: true, delete_branch: true, when_pipeline_succeeds: false });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [acts, runner]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="border-b bg-surface px-5 pb-0 pt-3">
        <div className="flex items-start gap-2">
          <Button variant="ghost" size="icon" className="-ml-2 size-7" aria-label="Back to Inbox" onClick={() => navigate({ screen: "inbox", mrId: row.id })}>
            <ArrowLeft className="size-4" />
          </Button>
          <span className="pt-[3px] font-mono text-[13px] text-muted-foreground">!{row.iid}</span>
          <h1 className="min-w-0 flex-1 pt-px text-[16px] font-semibold leading-snug">{row.title}</h1>
          <div className="flex shrink-0 items-center gap-1.5">
            <Button variant="ghost" size="icon" className="size-7" aria-label="Refresh from the forge" title="Refresh from the forge" onClick={onRefresh} disabled={refreshing}>
              <RotateCw className={cn("size-3.5", refreshing && "animate-spin")} />
            </Button>
            <Button variant="outline" size="sm" asChild>
              <a href={row.web_url} target="_blank" rel="noreferrer">
                <ExternalLink className="size-3.5" /> Open on {forgeName}
              </a>
            </Button>
            <HeaderActions acts={acts} run={runner.request} busy={runner.busy} mergeFirst={stage === "approved" || stage === "ready"} />
          </div>
        </div>
        <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 pl-7 text-2xs text-muted-foreground">
          <StageChip stage={stage} />
          <span className="font-mono">{row.project_name}</span>·<span className="font-mono">{row.author}</span>·
          <span className="font-mono">
            {row.source_branch} → {row.target_branch}
          </span>
          ·
          <span className="font-mono">
            <span className="text-green">+{formatCount(row.additions)}</span> <span className="text-red">−{formatCount(row.deletions)}</span>
          </span>
          {row.stage_since && row.state === "opened" && <span>· in this stage {ageShort(row.stage_since)}</span>}
        </div>
        {page.paused && (
          <div className="mt-2 rounded-md border border-orange/40 bg-orange-soft px-3 py-1.5 text-xs text-orange">
            Posting is paused, so approve, merge and comment are turned off. Resume posting from the sidebar to use them.
          </div>
        )}
        {!!refreshError && (
          <div className="mt-2 text-xs text-muted-foreground">
            Couldn't refresh from {forgeName}: {refreshError instanceof Error ? refreshError.message : String(refreshError)}. Showing the last synced copy.
          </div>
        )}
        <nav className="-mb-px mt-2 flex gap-0.5 overflow-x-auto" role="tablist" aria-label="Merge request sections">
          {TABS.map((t) => (
            <button
              key={t.id}
              role="tab"
              type="button"
              aria-selected={tab === t.id}
              onClick={() => setTab(t.id)}
              title={`${t.label} (${t.key})`}
              className={cn(
                "flex items-center gap-1.5 whitespace-nowrap border-b-2 px-2.5 pb-2 pt-1 text-[12.5px]",
                tab === t.id ? "border-brand font-medium text-foreground" : "border-transparent text-muted-foreground hover:text-foreground",
              )}
            >
              {t.label}
              <TabHint tab={t.id} row={row} />
            </button>
          ))}
        </nav>
      </header>

      <div className="flex min-h-0 flex-1">
        <main className="min-w-0 flex-1 overflow-auto">
          {tab === "overview" && <OverviewTab page={page} onTab={setTab} />}
          {tab === "conversation" && <ConversationTab row={row} acts={acts} />}
          {tab === "changes" && <ChangesTab row={row} />}
          {tab === "commits" && <CommitsTab row={row} />}
          {tab === "pipeline" && <PipelineTab row={row} acts={acts} request={runner.request} forgeName={forgeName} />}
          {tab === "warden" && <WardenTab row={row} paused={page.paused} forgeName={forgeName} />}
          {tab === "activity" && <ActivityTab page={page} />}
        </main>
        <Sidebar page={page} acts={acts} />
      </div>
      {runner.dialogs}
    </div>
  );
}

function TabHint({ tab, row }: { tab: MrTab; row: MrRow }) {
  if (tab === "conversation" && row.unresolved_threads) return <Badge tone="orange">{row.unresolved_threads}</Badge>;
  if (tab === "changes" && row.behind_review) return <span className="size-1.5 rounded-full bg-orange" title="New commits since Warden's review" />;
  if (tab === "pipeline") {
    const d = pipelineDot(row);
    return d.tone === "none" ? null : <Dot tone={d.tone} label={d.label} />;
  }
  if (tab === "warden" && row.finding_counts.draft > 0) return <Badge tone="orange">{row.finding_counts.draft}</Badge>;
  return null;
}

// ---- header actions --------------------------------------------------------------------------

function HeaderActions({ acts, run, busy, mergeFirst }: { acts: PageActions; run: (a: MrAction) => void; busy: boolean; mergeFirst: boolean }) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (!box.current?.contains(e.target as Node)) setOpen(false);
    };
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("mousedown", close);
      document.removeEventListener("keydown", esc);
    };
  }, [open]);

  type MoreItem = { label: string; action: MrAction; show: boolean; danger?: boolean };
  const items: MoreItem[] = [
    { label: "Merge…", action: { type: "merge", squash: true, delete_branch: true, when_pipeline_succeeds: false }, show: acts.merge && !mergeFirst },
    { label: "Request changes…", action: { type: "request_changes", body: "" }, show: acts.requestChanges },
    { label: "Withdraw approval", action: { type: "unapprove" }, show: acts.unapprove },
    { label: "Mark as draft", action: { type: "set_draft", draft: true }, show: acts.markDraft },
    { label: "Rebase onto target", action: { type: "rebase" }, show: acts.rebase },
    { label: "Retry pipeline", action: { type: "retry_pipeline" }, show: acts.retryPipeline },
    { label: "Reopen", action: { type: "reopen" }, show: acts.reopen },
    { label: "Close merge request", action: { type: "close" }, show: acts.close, danger: true },
  ];
  const more = items.filter((m) => m.show);

  return (
    <>
      {acts.markReady && (
        <Button variant="outline" size="sm" disabled={busy} onClick={() => run({ type: "set_draft", draft: false })}>
          Mark ready
        </Button>
      )}
      {acts.approve && (
        <Button variant="outline" size="sm" disabled={busy} onClick={() => run({ type: "approve" })} title="Approve (A)">
          <Check className="size-3.5" /> Approve
        </Button>
      )}
      {acts.merge && mergeFirst && (
        <Button size="sm" disabled={busy} onClick={() => run({ type: "merge", squash: true, delete_branch: true, when_pipeline_succeeds: false })} title="Merge (M)">
          <GitMerge className="size-3.5" /> Merge…
        </Button>
      )}
      {more.length > 0 && (
        <div className="relative" ref={box}>
          <Button variant="outline" size="sm" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
            More <ChevronDown className="size-3.5" />
          </Button>
          {open && (
            <div role="menu" className="absolute right-0 top-full z-20 mt-1 min-w-[190px] rounded-md border bg-surface p-1 shadow-lg">
              {more.map((m) => (
                <button
                  key={m.label}
                  role="menuitem"
                  type="button"
                  className={cn("block w-full rounded px-2.5 py-1.5 text-left text-[12.5px] hover:bg-surface-2", m.danger && "text-red")}
                  onClick={() => {
                    setOpen(false);
                    run(m.action);
                  }}
                >
                  {m.label}
                </button>
              ))}
            </div>
          )}
        </div>
      )}
      {busy && <Loader2 className="size-4 animate-spin text-muted-foreground" aria-label="Working" />}
    </>
  );
}

// ---- overview -------------------------------------------------------------------------------

const CHECK_ICON: Record<CheckState, React.ReactNode> = {
  ok: <Check className="size-3.5 text-green" />,
  fail: <X className="size-3.5 text-red" />,
  wait: <CircleDashed className="size-3.5 text-brand" />,
  unknown: <HelpCircle className="size-3.5 text-muted-foreground" />,
};

function OverviewTab({ page, onTab }: { page: MrPage; onTab: (t: MrTab) => void }) {
  const row = page.row;
  const items = mergeChecklist(row);
  const summary = checklistSummary(items, row.state);
  const ready = summary === "Ready to merge";
  const info = row.stage_info;
  const recent = [...page.events].sort((a, b) => b.at.localeCompare(a.at)).slice(0, 6);

  return (
    <div className="grid max-w-[860px] gap-4 px-5 py-4">
      <section className="rounded-lg border bg-surface">
        <div className={cn("flex items-center gap-2 border-b px-3.5 py-2.5 text-[13px] font-semibold", ready ? "text-green" : row.state === "opened" ? "text-foreground" : "text-muted-foreground")}>
          {ready ? <Check className="size-4" /> : row.state === "opened" ? <X className="size-4 text-red" /> : <GitMerge className="size-4" />}
          {summary}
          {row.state === "opened" && info.waiting_role !== "nobody" && (
            <span className="ml-auto text-2xs font-normal text-muted-foreground">
              Waiting on {waitingText(info.waiting_role, info.waiting_on)}
              {row.stage_since ? ` for ${ageShort(row.stage_since)}` : ""}
            </span>
          )}
        </div>
        {row.state === "opened" && (
          <ul className="grid gap-1 px-3.5 py-2.5 text-[12.5px]">
            {items.map((i) => (
              <li key={i.key} className="flex items-center gap-2">
                {CHECK_ICON[i.state]}
                <span className={cn(i.state === "fail" ? "text-foreground" : "text-muted-foreground")}>{i.label}</span>
                {i.key === "threads" && i.state === "fail" && <LinkButton onClick={() => onTab("conversation")}>Open threads</LinkButton>}
                {i.key === "pipeline" && i.state === "fail" && <LinkButton onClick={() => onTab("pipeline")}>See jobs</LinkButton>}
                {i.key === "warden" && i.state === "wait" && <LinkButton onClick={() => onTab("warden")}>Warden review</LinkButton>}
              </li>
            ))}
          </ul>
        )}
        {row.merge_status && row.state === "opened" && <div className="border-t px-3.5 py-1.5 font-mono text-2xs text-muted-foreground">forge merge status: {row.merge_status}</div>}
      </section>

      <section>
        <h3 className="mb-1.5 text-2xs font-semibold uppercase tracking-[.04em] text-muted-foreground">Description</h3>
        {row.description.trim() ? (
          <div className="rounded-lg border bg-surface px-3.5 py-3 text-[12.5px] leading-relaxed">
            <RichText text={row.description} />
          </div>
        ) : (
          <p className="text-[12.5px] text-muted-foreground">No description.</p>
        )}
      </section>

      <section>
        <h3 className="mb-1.5 flex items-center text-2xs font-semibold uppercase tracking-[.04em] text-muted-foreground">
          Latest activity
          <span className="flex-1" />
          <LinkButton onClick={() => onTab("activity")}>All activity</LinkButton>
        </h3>
        {recent.length === 0 ? (
          <p className="text-[12.5px] text-muted-foreground">Nothing recorded yet.</p>
        ) : (
          <ul className="grid gap-1.5 text-[12.5px]">
            {recent.map((e) => (
              <li key={e.id} className="flex items-center gap-2">
                <Avatar name={e.actor || "warden"} size={16} />
                <span className="min-w-0 flex-1 truncate">{eventText(e)}</span>
                <span className="font-mono text-2xs text-muted-foreground">{shortRelative(e.at)}</span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}

function LinkButton({ children, onClick }: { children: React.ReactNode; onClick: () => void }) {
  return (
    <button type="button" onClick={onClick} className="text-2xs font-normal normal-case tracking-normal text-brand hover:underline">
      {children}
    </button>
  );
}

// ---- conversation ---------------------------------------------------------------------------

function ConversationTab({ row, acts }: { row: MrRow; acts: PageActions }) {
  const q = useMrDiscussions(row.id);
  const act = useMrAction();
  const [onlyOpen, setOnlyOpen] = useState(false);
  const [body, setBody] = useState("");
  const threads = useMemo(() => sortThreads(q.data ?? [], onlyOpen), [q.data, onlyOpen]);
  const open = unresolvedCount(q.data ?? []);

  const post = () => {
    const text = body.trim();
    if (!text) return;
    act.mutate({ mrId: row.id, action: { type: "comment", body: text }, label: "Comment posted" }, { onSuccess: () => setBody("") });
  };

  return (
    <div className="grid max-w-[860px] gap-3 px-5 py-4">
      <div className="flex items-center gap-2 text-[12.5px]">
        <b className="font-semibold">{q.data ? `${q.data.length} ${q.data.length === 1 ? "thread" : "threads"}` : "Threads"}</b>
        {open > 0 && <Badge tone="orange">{open} unresolved</Badge>}
        <span className="flex-1" />
        <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <input type="checkbox" checked={onlyOpen} onChange={(e) => setOnlyOpen(e.target.checked)} /> Unresolved only
        </label>
      </div>

      {q.isLoading ? (
        <Loading label="Loading threads from the forge…" />
      ) : q.error ? (
        <ErrorBox error={q.error} />
      ) : threads.length === 0 ? (
        <EmptyState title={onlyOpen ? "No unresolved threads" : "No comments yet"} />
      ) : (
        threads.map((d) => <Thread key={d.id} mrId={row.id} d={d} acts={acts} />)
      )}

      {acts.comment && (
        <div className="grid gap-2 rounded-lg border bg-surface p-3">
          <Textarea value={body} onChange={(e) => setBody(e.target.value)} rows={3} placeholder="Write a comment…" aria-label="New comment" />
          <div className="flex justify-end">
            <Button size="sm" disabled={!body.trim() || act.isPending} onClick={post}>
              <MessageSquare className="size-3.5" /> Comment
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

function Thread({ mrId, d, acts }: { mrId: number; d: ForgeDiscussion; acts: PageActions }) {
  const act = useMrAction();
  const [replying, setReplying] = useState(false);
  const [body, setBody] = useState("");
  const first = d.notes[0];
  const open = d.resolvable && !d.resolved;

  const reply = () => {
    const text = body.trim();
    if (!text) return;
    act.mutate(
      { mrId, action: { type: "reply", discussion_id: d.id, body: text }, label: "Reply posted" },
      {
        onSuccess: () => {
          setBody("");
          setReplying(false);
        },
      },
    );
  };

  return (
    <article className={cn("rounded-lg border bg-surface", open && "border-orange/50")}>
      {(first?.path || d.resolvable) && (
        <div className="flex items-center gap-2 border-b px-3 py-1.5 text-2xs text-muted-foreground">
          {first?.path && (
            <span className="truncate font-mono">
              {first.path}
              {first.line != null ? `:${first.line}` : ""}
            </span>
          )}
          <span className="flex-1" />
          {d.resolvable && (d.resolved ? <Badge tone="green">resolved</Badge> : <Badge tone="orange">unresolved</Badge>)}
        </div>
      )}
      <div className="grid gap-2.5 px-3 py-2.5">
        {d.notes.map((n) => (
          <div key={n.id} className="flex gap-2">
            <Avatar name={n.author} size={20} />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2 text-2xs">
                <b className="font-semibold">{n.author}</b>
                {n.created_at && <span className="font-mono text-muted-foreground">{shortRelative(n.created_at)}</span>}
              </div>
              <div className="text-[12.5px] leading-relaxed">
                <RichText text={noteText(n.body)} />
              </div>
            </div>
          </div>
        ))}
      </div>
      {(acts.reply || (acts.resolve && d.resolvable)) && (
        <div className="border-t px-3 py-2">
          {replying ? (
            <div className="grid gap-2">
              <Textarea value={body} onChange={(e) => setBody(e.target.value)} rows={2} autoFocus placeholder="Reply…" aria-label="Reply" />
              <div className="flex justify-end gap-1.5">
                <Button size="sm" variant="ghost" onClick={() => setReplying(false)}>
                  Cancel
                </Button>
                <Button size="sm" disabled={!body.trim() || act.isPending} onClick={reply}>
                  Reply
                </Button>
              </div>
            </div>
          ) : (
            <div className="flex gap-1.5">
              {acts.reply && (
                <Button size="sm" variant="ghost" onClick={() => setReplying(true)}>
                  Reply
                </Button>
              )}
              {acts.resolve && d.resolvable && (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={act.isPending}
                  onClick={() => act.mutate({ mrId, action: { type: "resolve", discussion_id: d.id, resolved: !d.resolved }, label: d.resolved ? "Thread reopened" : "Thread resolved" })}
                >
                  {d.resolved ? "Reopen thread" : "Resolve thread"}
                </Button>
              )}
            </div>
          )}
        </div>
      )}
    </article>
  );
}

// ---- changes --------------------------------------------------------------------------------

function ChangesTab({ row }: { row: MrRow }) {
  const q = useMrChanges(row.id);
  const run = useRun(row.latest_run?.id).data;
  const [sel, setSel] = useState<string | null>(null);
  const files = q.data ?? [];
  const current: FileDiff | undefined = files.find((f) => filePath(f) === sel) ?? files[0];
  const findings = useMemo(() => (run && current ? run.findings.filter((f) => f.file === filePath(current)) : []), [run, current]);
  const counts = useMemo(() => {
    const m = new Map<string, number>();
    run?.findings.forEach((f) => m.set(f.file, (m.get(f.file) ?? 0) + 1));
    return m;
  }, [run]);

  if (q.isLoading) return <Loading label="Loading changes from the forge…" />;
  if (q.error) return <ErrorBox error={q.error} />;
  if (files.length === 0) return <EmptyState title="No file changes" />;

  return (
    <div className="flex h-full min-h-0">
      <aside className="w-[240px] shrink-0 overflow-auto border-r bg-surface py-1">
        {row.behind_review && (
          <div className="mx-2 my-1 rounded-md bg-orange-soft px-2 py-1.5 text-2xs text-orange">New commits since Warden's review. Its findings may point at old lines.</div>
        )}
        {files.map((f) => {
          const p = filePath(f);
          const s = fileStats(f);
          const n = counts.get(p) ?? 0;
          return (
            <button
              key={p}
              type="button"
              onClick={() => setSel(p)}
              className={cn("flex w-full items-center gap-1.5 px-3 py-1 text-left text-xs", current === f ? "bg-brand-soft" : "hover:bg-surface-2")}
              title={p}
            >
              <span className="min-w-0 flex-1 truncate font-mono">{p.split("/").pop()}</span>
              {n > 0 && <Badge tone="orange">{n}</Badge>}
              <span className="font-mono text-2xs text-green">+{s.additions}</span>
              <span className="font-mono text-2xs text-red">−{s.deletions}</span>
            </button>
          );
        })}
      </aside>
      <div className="min-w-0 flex-1 overflow-auto">{current && <DiffView key={filePath(current)} file={current} findings={findings} />}</div>
    </div>
  );
}

// ---- commits --------------------------------------------------------------------------------

function CommitsTab({ row }: { row: MrRow }) {
  const q = useMrCommits(row.id);
  const commits = q.data ?? [];
  const marks = useMemo(() => commitMarks(commits, row.last_reviewed_sha), [commits, row.last_reviewed_sha]);

  if (q.isLoading) return <Loading label="Loading commits from the forge…" />;
  if (q.error) return <ErrorBox error={q.error} />;
  if (commits.length === 0) return <EmptyState title="No commits" />;

  return (
    <div className="max-w-[860px] px-5 py-4">
      {marks.fresh.size > 0 && (
        <p className="mb-2 text-xs text-orange">
          {marks.fresh.size} new {marks.fresh.size === 1 ? "commit" : "commits"} since Warden's last review.
        </p>
      )}
      <ol className="overflow-hidden rounded-lg border bg-surface">
        {commits.map((c) => {
          const reviewed = marks.reviewedFound && (c.sha === row.last_reviewed_sha || c.sha.startsWith(row.last_reviewed_sha ?? "~"));
          return (
            <li key={c.sha} className={cn("border-b last:border-b-0", marks.fresh.has(c.sha) && "bg-orange-soft/50")}>
              <div className="flex items-center gap-2 px-3 py-2 text-[12.5px]">
                <Avatar name={c.author} size={18} />
                <span className="min-w-0 flex-1 truncate">{c.title}</span>
                {marks.fresh.has(c.sha) && <Badge tone="orange">new</Badge>}
                {reviewed && <Badge tone="blue">reviewed by Warden</Badge>}
                <span className="font-mono text-2xs text-muted-foreground">{c.sha.slice(0, 8)}</span>
                <span className="w-10 text-right font-mono text-2xs text-muted-foreground">{shortRelative(c.at)}</span>
              </div>
            </li>
          );
        })}
      </ol>
    </div>
  );
}

// ---- pipeline -------------------------------------------------------------------------------

function PipelineTab({ row, acts, request, forgeName }: { row: MrRow; acts: PageActions; request: (a: MrAction) => void; forgeName: string }) {
  const q = useMrPipeline(row.id);
  const { navigate } = useNav();
  const [logJob, setLogJob] = useState<string | null>(null);
  const p = q.data;

  const stages = useMemo(() => {
    const m = new Map<string, ForgeJob[]>();
    p?.jobs.forEach((j) => m.set(j.stage || "checks", [...(m.get(j.stage || "checks") ?? []), j]));
    return [...m.entries()];
  }, [p]);

  if (q.isLoading) return <Loading label="Loading pipeline from the forge…" />;
  if (q.error) return <ErrorBox error={q.error} />;
  if (!p) {
    return (
      <EmptyState title={`No ${forgeName} pipeline for this commit`}>
        {row.latest_run && row.ci_summary.total > 0 && (
          <Button size="sm" variant="outline" className="mt-3" onClick={() => navigate({ screen: "ci", runId: row.latest_run!.id })}>
            Open Warden's local CI run
          </Button>
        )}
      </EmptyState>
    );
  }

  const tone = pipelineTone(p.status);
  return (
    <div className="grid max-w-[960px] gap-3 px-5 py-4">
      <div className="flex items-center gap-2 text-[13px]">
        <Dot tone={tone.tone} label={tone.label} />
        <b className="font-semibold">{tone.label}</b>
        {p.id && <span className="font-mono text-2xs text-muted-foreground">#{p.id}</span>}
        <span className="font-mono text-2xs text-muted-foreground">{p.sha.slice(0, 8)}</span>
        <span className="flex-1" />
        {acts.retryPipeline && (
          <Button size="sm" variant="outline" onClick={() => request({ type: "retry_pipeline" })}>
            <RotateCw className="size-3.5" /> Retry pipeline
          </Button>
        )}
        {p.web_url && (
          <Button size="sm" variant="ghost" asChild>
            <a href={p.web_url} target="_blank" rel="noreferrer">
              <ExternalLink className="size-3.5" /> {forgeName}
            </a>
          </Button>
        )}
      </div>
      {stages.map(([stage, jobs]) => (
        <section key={stage} className="overflow-hidden rounded-lg border bg-surface">
          <h3 className="border-b bg-surface-2 px-3 py-1.5 text-2xs font-semibold uppercase tracking-[.04em] text-muted-foreground">{stage}</h3>
          {jobs.map((j) => {
            const t = pipelineTone(j.status);
            const retryable = acts.retryJob && (j.status === "failed" || j.status === "canceled" || j.status === "success");
            return (
              <div key={j.id} className="border-b last:border-b-0">
                <div className="flex items-center gap-2 px-3 py-1.5 text-[12.5px]">
                  <Dot tone={t.tone} label={t.label} />
                  <span className="min-w-0 flex-1 truncate font-mono text-xs">{j.name}</span>
                  {j.allow_failure && <Badge tone="grey">allowed to fail</Badge>}
                  <span className="w-14 text-right font-mono text-2xs text-muted-foreground">{j.duration_secs != null ? durationShort(j.duration_secs) : ""}</span>
                  <Button size="sm" variant="ghost" onClick={() => setLogJob(logJob === j.id ? null : j.id)}>
                    {logJob === j.id ? "Hide log" : "Log"}
                  </Button>
                  {retryable && (
                    <Button size="sm" variant="ghost" onClick={() => request({ type: "retry_job", job_id: j.id })}>
                      Retry
                    </Button>
                  )}
                </div>
                {logJob === j.id && <JobLog mrId={row.id} jobId={j.id} />}
              </div>
            );
          })}
        </section>
      ))}
    </div>
  );
}

function JobLog({ mrId, jobId }: { mrId: number; jobId: string }) {
  const q = useMrJobLog(mrId, jobId);
  if (q.isLoading) return <Loading label="Loading log…" />;
  if (q.error) return <ErrorBox error={q.error} />;
  return <pre className="max-h-[420px] overflow-auto bg-codebg px-3 py-2 font-mono text-[11.5px] leading-[1.45]">{q.data || "The log is empty."}</pre>;
}

function durationShort(s: number): string {
  if (s < 60) return `${Math.round(s)}s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m}m ${Math.round(s % 60)}s` : `${Math.floor(m / 60)}h ${m % 60}m`;
}

// ---- Warden review --------------------------------------------------------------------------

function WardenTab({ row, paused, forgeName }: { row: MrRow; paused: boolean; forgeName: string }) {
  const { navigate } = useNav();
  const settings = useSettings().data;
  const start = useStartReview();
  return (
    <div className="max-w-[900px]">
      {row.behind_review && (
        <div className="mx-5 mt-4 rounded-md border border-orange/40 bg-orange-soft px-3 py-2 text-xs text-orange">
          Commits were pushed after Warden's last review. Review again to check them.
        </div>
      )}
      <MrPreview
        row={row}
        maxTurns={settings?.max_turns ?? 30}
        postingPaused={paused}
        forgeName={forgeName}
        onOpen={() => row.latest_run && navigate({ screen: "review", runId: row.latest_run.id })}
        onReview={() => start.mutate(row.id)}
        starting={start.isPending}
      />
    </div>
  );
}

// ---- activity -------------------------------------------------------------------------------

function ActivityTab({ page }: { page: MrPage }) {
  const events = [...page.events].sort((a, b) => b.at.localeCompare(a.at));
  if (events.length === 0) return <EmptyState title="No activity recorded yet" />;
  return (
    <ol className="max-w-[760px] px-5 py-4">
      {events.map((e) => (
        <li key={e.id} className="relative flex gap-2.5 pb-3 pl-1">
          <span className="absolute bottom-0 left-[12px] top-5 w-px bg-border" aria-hidden />
          {e.kind === "stage" ? (
            <span className="z-[1] mt-0.5 grid size-[18px] shrink-0 place-items-center rounded-full border bg-surface">
              <span className="size-1.5 rounded-full bg-brand" />
            </span>
          ) : (
            <Avatar name={e.actor || "warden"} size={18} className="z-[1] mt-0.5" />
          )}
          <div className="min-w-0 flex-1 text-[12.5px]">
            <div className={cn(e.kind === "stage" && "text-muted-foreground")}>{eventText(e)}</div>
            {e.kind === "commented" && e.detail && <div className="mt-0.5 truncate text-xs text-muted-foreground">“{e.detail}”</div>}
          </div>
          <time className="shrink-0 font-mono text-2xs text-muted-foreground" title={e.at}>
            {shortRelative(e.at)}
          </time>
        </li>
      ))}
    </ol>
  );
}

// ---- sidebar --------------------------------------------------------------------------------

const REVIEWER_TONE = { approved: "green", changes_requested: "orange", commented: "blue", pending: "grey" } as const;
const REVIEWER_LABEL = { approved: "approved", changes_requested: "changes", commented: "commented", pending: "pending" } as const;

function Sidebar({ page, acts }: { page: MrPage; acts: PageActions }) {
  const row = page.row;
  const act = useMrAction();
  const info = row.stage_info;
  const save = (action: MrAction, label: string) => act.mutateAsync({ mrId: row.id, action, label });

  return (
    <aside className="hidden w-[260px] shrink-0 overflow-auto border-l bg-surface px-4 py-3 text-[12.5px] lg:block">
      {row.state === "opened" && (
        <SideBlock title="Waiting on">
          <div className="flex items-center gap-1.5">
            {info.waiting_on.slice(0, 3).map((u) => (
              <Avatar key={u} name={u} size={18} />
            ))}
            <span>{waitingText(info.waiting_role, info.waiting_on)}</span>
          </div>
          {row.stage_since && <div className="mt-0.5 text-2xs text-muted-foreground">for {ageShort(row.stage_since)}</div>}
          {info.blockers.length > 0 && (
            <ul className="mt-1.5 grid gap-0.5 text-2xs text-muted-foreground">
              {info.blockers.slice(0, 4).map((b, i) => (
                <li key={i}>· {blockerText(b)}</li>
              ))}
            </ul>
          )}
        </SideBlock>
      )}
      <SideBlock title="Author">
        <Person name={row.author} />
      </SideBlock>
      <EditableList
        title="Assignees"
        values={row.assignees}
        canEdit={acts.edit.assignees}
        placeholder="usernames, comma separated"
        parse={parseNames}
        onSave={(v) => save({ type: "set_assignees", usernames: v }, "Assignees updated")}
        render={(v) => <Person name={v} />}
      />
      <EditableList
        title="Reviewers"
        values={row.reviewers.map((r) => r.username)}
        canEdit={acts.edit.reviewers}
        placeholder="usernames, comma separated"
        parse={parseNames}
        onSave={(v) => save({ type: "set_reviewers", usernames: v }, "Reviewers updated")}
        render={(v) => {
          const r = row.reviewers.find((x) => x.username === v);
          return (
            <span className="flex items-center gap-1.5">
              <Person name={v} />
              {r && <Badge tone={REVIEWER_TONE[r.state]}>{REVIEWER_LABEL[r.state]}</Badge>}
            </span>
          );
        }}
      />
      <EditableList
        title="Labels"
        values={row.labels}
        canEdit={acts.edit.labels}
        placeholder="labels, comma separated"
        parse={parseLabels}
        inline
        onSave={(v) => save({ type: "set_labels", labels: v }, "Labels updated")}
        render={(v) => <Badge tone="outline">{v}</Badge>}
      />
      <SideBlock title="Approvals">
        {row.approved_by.length ? row.approved_by.join(", ") : <span className="text-muted-foreground">None yet</span>}
        {row.approvals_required > 0 && (
          <div className="text-2xs text-muted-foreground">
            {row.approvals_required - row.approvals_left} of {row.approvals_required} required
          </div>
        )}
      </SideBlock>
      <SideBlock title="Dates">
        <div className="grid gap-0.5 text-xs">
          <span>Opened {shortRelative(row.created_at)} ago</span>
          <span className="text-muted-foreground">Updated {shortRelative(row.updated_at)} ago</span>
          {row.merged_at && (
            <span className="text-green">
              Merged {shortRelative(row.merged_at)} ago{row.merged_by ? ` by ${row.merged_by}` : ""}
            </span>
          )}
          {row.closed_at && !row.merged_at && <span>Closed {shortRelative(row.closed_at)} ago</span>}
        </div>
      </SideBlock>
      {row.details_synced_at && <p className="mt-3 text-2xs text-muted-foreground">Synced {shortRelative(row.details_synced_at)} ago</p>}
    </aside>
  );
}

function SideBlock({ title, action, children }: { title: string; action?: React.ReactNode; children: React.ReactNode }) {
  return (
    <section className="border-b py-2.5 first:pt-0 last:border-b-0">
      <h3 className="mb-1 flex items-center text-2xs font-semibold uppercase tracking-[.04em] text-muted-foreground">
        {title}
        <span className="flex-1" />
        {action}
      </h3>
      {children}
    </section>
  );
}

function Person({ name }: { name: string }) {
  return (
    <span className="flex items-center gap-1.5">
      <Avatar name={name} size={18} />
      <span className="truncate">{name}</span>
    </span>
  );
}

function EditableList({
  title,
  values,
  canEdit,
  placeholder,
  parse,
  onSave,
  render,
  inline,
}: {
  title: string;
  values: string[];
  canEdit: boolean;
  placeholder: string;
  parse: (s: string) => string[];
  onSave: (v: string[]) => Promise<unknown>;
  render: (v: string) => React.ReactNode;
  inline?: boolean;
}) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState("");
  const [saving, setSaving] = useState(false);
  const start = () => {
    setText(values.join(", "));
    setEditing(true);
  };
  const commit = async () => {
    setSaving(true);
    try {
      await onSave(parse(text));
      setEditing(false);
    } catch {
      // the mutation already toasted the error; keep the editor open
    } finally {
      setSaving(false);
    }
  };
  return (
    <SideBlock
      title={title}
      action={
        canEdit && !editing ? (
          <button type="button" onClick={start} className="text-muted-foreground hover:text-foreground" aria-label={`Edit ${title.toLowerCase()}`}>
            <Pencil className="size-3" />
          </button>
        ) : undefined
      }
    >
      {editing ? (
        <form
          className="grid gap-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            void commit();
          }}
        >
          <Input value={text} onChange={(e) => setText(e.target.value)} placeholder={placeholder} autoFocus aria-label={title} className="h-7 text-xs" />
          <div className="flex justify-end gap-1">
            <Button type="button" size="sm" variant="ghost" onClick={() => setEditing(false)}>
              Cancel
            </Button>
            <Button type="submit" size="sm" disabled={saving}>
              Save
            </Button>
          </div>
        </form>
      ) : values.length === 0 ? (
        <span className="text-muted-foreground">None</span>
      ) : (
        <div className={cn(inline ? "flex flex-wrap gap-1" : "grid gap-1")}>
          {values.map((v) => (
            <span key={v}>{render(v)}</span>
          ))}
        </div>
      )}
    </SideBlock>
  );
}
