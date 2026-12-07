// Shared MR-workspace display pieces: stage chip, whose turn, blockers, people, ages, pipeline dot.
// Used by the Inbox, MR page, Board, Your turn, Timeline and People screens.
import type { Blocker } from "@/bindings/Blocker";
import type { MrRow } from "@/bindings/MrRow";
import type { MrStage } from "@/bindings/MrStage";
import type { PipelineStatus } from "@/bindings/PipelineStatus";
import type { TurnReason } from "@/bindings/TurnReason";
import type { WaitRole } from "@/bindings/WaitRole";
import type { DotTone } from "@/components/inbox/inbox-logic";
import { ciDot } from "@/components/inbox/inbox-logic";
import { cn } from "@/lib/utils";

/** Board column order (merged and closed share the last column). */
export const STAGES: MrStage[] = ["draft", "needs_review", "changes_requested", "approved", "ready", "merged"];

const STAGE_META: Record<MrStage, { label: string; cls: string; bar: string }> = {
  draft: { label: "Draft", cls: "bg-surface-2 text-muted-foreground", bar: "hsl(var(--muted) / .45)" },
  needs_review: { label: "Needs review", cls: "bg-brand-soft text-brand", bar: "hsl(var(--brand) / .55)" },
  changes_requested: { label: "Changes requested", cls: "bg-orange-soft text-orange", bar: "hsl(var(--orange))" },
  approved: { label: "Approved", cls: "bg-[hsl(var(--brand)/.14)] text-brand", bar: "hsl(var(--brand))" },
  ready: { label: "Ready to merge", cls: "bg-green-soft text-green", bar: "hsl(var(--green))" },
  merged: { label: "Merged", cls: "bg-green-soft text-green", bar: "hsl(var(--green) / .6)" },
  closed: { label: "Closed", cls: "bg-surface-2 text-muted-foreground", bar: "hsl(var(--muted) / .3)" },
};

export function stageLabel(s: MrStage): string {
  return STAGE_META[s].label;
}

/** CSS colour for timeline bars and legends. */
export function stageColor(s: MrStage): string {
  return STAGE_META[s].bar;
}

export function StageChip({ stage, className }: { stage: MrStage; className?: string }) {
  return (
    <span className={cn("inline-flex h-[19px] items-center whitespace-nowrap rounded-full px-[7px] text-[11.5px] font-medium", STAGE_META[stage].cls, className)}>
      {STAGE_META[stage].label}
    </span>
  );
}

export function turnLabel(t: TurnReason): string {
  switch (t) {
    case "review_requested":
      return "Review requested";
    case "changes_requested":
      return "Changes requested on your MR";
    case "ci_failed":
      return "Pipeline failed on your MR";
    case "blocked":
      return "Approved, but blocked";
    case "ready_to_merge":
      return "Ready to merge";
  }
}

/** One line per blocker, in plain words. */
export function blockerText(b: Blocker): string {
  switch (b.kind) {
    case "draft":
      return "Marked as draft";
    case "needs_approval":
      return b.left > 1 ? `Needs ${b.left} more approvals` : "Needs an approval";
    case "changes_requested":
      return `Changes requested by ${b.by.join(", ")}`;
    case "ci_failed":
      return "Pipeline failed";
    case "ci_running":
      return "Pipeline still running";
    case "conflicts":
      return "Conflicts with the target branch";
    case "needs_rebase":
      return "Needs a rebase";
    case "unresolved_threads":
      return b.count > 0 ? `${b.count} unresolved ${b.count === 1 ? "thread" : "threads"}` : "Unresolved threads";
    case "not_reviewed_by_warden":
      return "Warden hasn't reviewed the latest commit";
    case "forge":
      return `Forge says: ${b.status}`;
  }
}

/** "Ravi", "Meera and Tom", "the pipeline", "Warden". */
export function waitingText(role: WaitRole, who: string[]): string {
  switch (role) {
    case "ci":
      return "the pipeline";
    case "warden":
      return "Warden";
    case "nobody":
      return "nobody";
    default:
      if (who.length === 0) return role === "reviewers" ? "a reviewer" : "the author";
      if (who.length <= 2) return who.join(" and ");
      return `${who[0]} and ${who.length - 1} others`;
  }
}

const DAY = 86_400_000;

/** Whole days since `iso` (0 for today or unknown). */
export function daysSince(iso: string | null | undefined, now: number = Date.now()): number {
  if (!iso) return 0;
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return 0;
  return Math.max(0, Math.floor((now - t) / DAY));
}

/** "4h", "2d", "3w" since `iso` ("" when unknown). */
export function ageShort(iso: string | null | undefined, now: number = Date.now()): string {
  if (!iso) return "";
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return "";
  const ms = Math.max(0, now - t);
  const h = Math.floor(ms / 3_600_000);
  if (h < 1) return `${Math.max(1, Math.floor(ms / 60_000))}m`;
  if (h < 24) return `${h}h`;
  const d = Math.floor(h / 24);
  if (d < 14) return `${d}d`;
  return `${Math.floor(d / 7)}w`;
}

/** "36h" / "2.4d" from hours. */
export function hoursShort(h: number | null | undefined): string {
  if (h == null) return "—";
  if (h < 48) return `${Math.round(h)}h`;
  return `${(h / 24).toFixed(1)}d`;
}

const AVATAR_COLORS = ["#2f5bd3", "#1d8048", "#b8640f", "#8a3fb8", "#c2362c", "#0f7a8a", "#5b6474", "#a3477a"];

export function avatarColor(name: string): string {
  let h = 0;
  for (const c of name.toLowerCase()) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return AVATAR_COLORS[h % AVATAR_COLORS.length];
}

export function Avatar({ name, size = 20, className }: { name: string; size?: number; className?: string }) {
  return (
    <span
      title={name}
      aria-hidden
      className={cn("inline-grid shrink-0 place-items-center rounded-full font-semibold uppercase text-white", className)}
      style={{ width: size, height: size, fontSize: Math.round(size * 0.45), background: avatarColor(name) }}
    >
      {name.replace(/^@/, "").slice(0, 2)}
    </span>
  );
}

/** Forge pipeline when the forge has one, else Warden's local CI run. */
export function pipelineDot(row: Pick<MrRow, "pipeline" | "ci_summary" | "head_sha">): { tone: DotTone; label: string } {
  const p = row.pipeline;
  if (!p) {
    const local = ciDot(row.ci_summary);
    return { tone: local.tone, label: local.tone === "none" ? "No pipeline" : `Warden CI: ${local.label.replace(/^CI:? ?/, "")}` };
  }
  return pipelineTone(p.status);
}

export function pipelineTone(s: PipelineStatus): { tone: DotTone; label: string } {
  switch (s) {
    case "success":
      return { tone: "green", label: "Pipeline passed" };
    case "failed":
      return { tone: "red", label: "Pipeline failed" };
    case "running":
    case "pending":
      return { tone: "blue", label: `Pipeline ${s}` };
    case "canceled":
      return { tone: "orange", label: "Pipeline canceled" };
    case "manual":
      return { tone: "orange", label: "Pipeline waiting for a manual job" };
    default:
      return { tone: "none", label: `Pipeline ${s}` };
  }
}

/** The stage a row shows (stage_info is computed live; the stored stage is the fallback). */
export function rowStage(row: Pick<MrRow, "stage" | "stage_info" | "state">): MrStage {
  if (row.state === "merged") return "merged";
  if (row.state === "closed") return "closed";
  return row.stage_info?.stage ?? row.stage;
}

/** Text filter over the fields people search MRs by. */
export function matchesText(row: Pick<MrRow, "iid" | "title" | "author" | "project_name" | "labels" | "assignees" | "source_branch">, q: string): boolean {
  const s = q.trim().toLowerCase();
  if (!s) return true;
  return [`!${row.iid}`, row.title, row.author, row.project_name, row.source_branch, ...row.labels, ...row.assignees].some((v) => v.toLowerCase().includes(s));
}
