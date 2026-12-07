// MR actions shared by the MR page, Board and command palette: confirm dialogs for writes that
// can't be taken back (approve, request changes, merge, close), and the merge options dialog.
import { useState } from "react";

import type { MrAction } from "@/bindings/MrAction";
import type { MrActionKind } from "@/bindings/MrActionKind";
import type { MrRow } from "@/bindings/MrRow";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Textarea } from "@/components/ui/textarea";
import { useMrAction } from "@/lib/queries";
import { blockerText } from "./stage";

/** Action kind of an action value (merge "when pipeline succeeds" is its own kind). */
export function actionKind(a: MrAction): MrActionKind {
  return a.type === "merge" && a.when_pipeline_succeeds ? "auto_merge" : a.type;
}

/** Past-tense toast for a finished action. */
export function actionDoneLabel(a: MrAction, iid: number): string {
  const n = `!${iid}`;
  switch (a.type) {
    case "comment":
      return `Commented on ${n}`;
    case "reply":
      return "Reply posted";
    case "resolve":
      return a.resolved ? "Thread resolved" : "Thread reopened";
    case "approve":
      return `Approved ${n}`;
    case "unapprove":
      return `Approval withdrawn on ${n}`;
    case "request_changes":
      return `Requested changes on ${n}`;
    case "set_assignees":
      return "Assignees updated";
    case "set_reviewers":
      return "Reviewers updated";
    case "set_labels":
      return "Labels updated";
    case "set_draft":
      return a.draft ? `${n} marked as draft` : `${n} marked ready`;
    case "close":
      return `Closed ${n}`;
    case "reopen":
      return `Reopened ${n}`;
    case "rebase":
      return `Rebase started for ${n}`;
    case "retry_pipeline":
      return "Pipeline restarted";
    case "retry_job":
      return "Job restarted";
    case "merge":
      return a.when_pipeline_succeeds ? `${n} will merge when the pipeline passes` : `Merged ${n}`;
  }
}

// An action asked for somewhere without the MR's dialogs (command palette): the MR page picks it
// up when it opens and runs it through its own confirm step.
let queued: { mrId: number; action: MrAction } | null = null;

export function queueMrAction(mrId: number, action: MrAction): void {
  queued = { mrId, action };
}

export function takeQueuedMrAction(mrId: number): MrAction | null {
  if (!queued || queued.mrId !== mrId) return null;
  const a = queued.action;
  queued = null;
  return a;
}

/** Kinds that ask before running. */
export const CONFIRM_KINDS: MrActionKind[] = ["approve", "unapprove", "request_changes", "close", "merge", "auto_merge", "rebase"];

export type PendingConfirm = { title: string; body: string; confirm: string; danger?: boolean; action: MrAction };

/** Confirm text for a write; `null` = run it without asking. */
export function confirmFor(a: MrAction, row: Pick<MrRow, "iid" | "title" | "target_branch">): PendingConfirm | null {
  const n = `!${row.iid} ${row.title}`;
  switch (a.type) {
    case "approve":
      return { title: "Approve this merge request?", body: `Your approval is added on the forge for ${n}.`, confirm: "Approve", action: a };
    case "unapprove":
      return { title: "Withdraw your approval?", body: n, confirm: "Withdraw approval", action: a };
    case "close":
      return { title: "Close this merge request?", body: `${n} is closed without merging. You can reopen it later.`, confirm: "Close", danger: true, action: a };
    case "rebase":
      return { title: `Rebase onto ${row.target_branch}?`, body: `The source branch of ${n} is rebased on the forge. This rewrites its commits.`, confirm: "Rebase", action: a };
    default:
      return null;
  }
}

/** Runs actions for one MR with the confirm step built in. Render `dialogs` once. */
export function useMrActionRunner(row: Pick<MrRow, "id" | "iid" | "title" | "target_branch" | "source_branch" | "stage_info" | "draft"> | null | undefined) {
  const mutation = useMrAction();
  const [pending, setPending] = useState<PendingConfirm | null>(null);
  const [mergeOpen, setMergeOpen] = useState(false);
  const [changesOpen, setChangesOpen] = useState(false);

  const run = (action: MrAction) => {
    if (!row) return Promise.resolve();
    return mutation.mutateAsync({ mrId: row.id, action, label: actionDoneLabel(action, row.iid) }).then(
      () => undefined,
      () => undefined,
    );
  };

  /** Asks first when the action needs it (merge and request changes open their own dialogs). */
  const request = (action: MrAction) => {
    if (!row) return;
    if (action.type === "merge") return setMergeOpen(true);
    if (action.type === "request_changes" && !action.body) return setChangesOpen(true);
    const c = confirmFor(action, row);
    if (c) setPending(c);
    else void run(action);
  };

  const dialogs = row ? (
    <>
      <Dialog open={!!pending} onOpenChange={(o) => !o && setPending(null)}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>{pending?.title}</DialogTitle>
            <DialogDescription>{pending?.body}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setPending(null)}>
              Cancel
            </Button>
            <Button
              autoFocus
              variant={pending?.danger ? "destructive" : "default"}
              disabled={mutation.isPending}
              onClick={() => {
                const a = pending!.action;
                setPending(null);
                void run(a);
              }}
            >
              {pending?.confirm}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <MergeDialog
        open={mergeOpen}
        onOpenChange={setMergeOpen}
        row={row}
        busy={mutation.isPending}
        onMerge={(a) => {
          setMergeOpen(false);
          void run(a);
        }}
      />
      <RequestChangesDialog
        open={changesOpen}
        onOpenChange={setChangesOpen}
        iid={row.iid}
        busy={mutation.isPending}
        onSubmit={(body) => {
          setChangesOpen(false);
          void run({ type: "request_changes", body });
        }}
      />
    </>
  ) : null;

  return { request, run, busy: mutation.isPending, dialogs };
}

export function MergeDialog({
  open,
  onOpenChange,
  row,
  busy,
  onMerge,
  canAutoMerge = true,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  row: Pick<MrRow, "iid" | "title" | "source_branch" | "target_branch" | "stage_info">;
  busy?: boolean;
  onMerge: (a: MrAction) => void;
  canAutoMerge?: boolean;
}) {
  const [squash, setSquash] = useState(true);
  const [deleteBranch, setDeleteBranch] = useState(true);
  const blockers = row.stage_info.blockers.filter((b) => b.kind !== "ci_running");
  const running = row.stage_info.blockers.some((b) => b.kind === "ci_running");
  const [whenGreen, setWhenGreen] = useState(running && canAutoMerge);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>
            Merge !{row.iid} into {row.target_branch}?
          </DialogTitle>
          <DialogDescription>{row.title}</DialogDescription>
        </DialogHeader>
        {blockers.length > 0 && (
          <div className="rounded-md border border-orange/40 bg-orange-soft px-3 py-2 text-xs text-orange">
            <b className="font-semibold">Still blocked:</b> {blockers.map(blockerText).join(" · ")}. The forge may refuse the merge.
          </div>
        )}
        <div className="grid gap-2 text-[13px]">
          <label className="flex items-center gap-2">
            <Checkbox checked={squash} onCheckedChange={(v) => setSquash(v === true)} /> Squash commits
          </label>
          <label className="flex items-center gap-2">
            <Checkbox checked={deleteBranch} onCheckedChange={(v) => setDeleteBranch(v === true)} /> Delete <span className="font-mono text-xs">{row.source_branch}</span> after merging
          </label>
          {canAutoMerge && (
            <label className="flex items-center gap-2">
              <Checkbox checked={whenGreen} onCheckedChange={(v) => setWhenGreen(v === true)} /> Merge when the pipeline succeeds
            </label>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            Cancel
          </Button>
          <Button autoFocus disabled={busy} onClick={() => onMerge({ type: "merge", squash, delete_branch: deleteBranch, when_pipeline_succeeds: canAutoMerge && whenGreen })}>
            {whenGreen && canAutoMerge ? "Merge when green" : "Merge"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function RequestChangesDialog({ open, onOpenChange, iid, busy, onSubmit }: { open: boolean; onOpenChange: (o: boolean) => void; iid: number; busy?: boolean; onSubmit: (body: string) => void }) {
  const [body, setBody] = useState("");
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>Request changes on !{iid}</DialogTitle>
          <DialogDescription>Say what needs to change. This is posted on the merge request.</DialogDescription>
        </DialogHeader>
        <Textarea value={body} onChange={(e) => setBody(e.target.value)} rows={5} placeholder="What should change?" aria-label="What should change" />
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            Cancel
          </Button>
          <Button disabled={busy || !body.trim()} onClick={() => onSubmit(body.trim())}>
            Request changes
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
