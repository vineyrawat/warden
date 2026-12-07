// One MR card on the Board (mockup `.card`): id + project + pipeline, title, people and ages,
// Warden's verdict, labels. The selected card shows Approve / Merge… buttons.
import { forwardRef } from "react";

import type { MrRow } from "@/bindings/MrRow";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dot } from "@/components/inbox/bits";
import { verdictMeta } from "@/components/inbox/inbox-logic";
import { Avatar, ageShort, daysSince, pipelineDot, waitingText } from "@/components/mr/stage";
import { cn } from "@/lib/utils";
import { canDrag, cardActions, daysInStage, idleFor, isIdle, isOpen, isStuck } from "./board-logic";

export type CardProps = {
  row: MrRow;
  selected: boolean;
  now: number;
  idleDays: number;
  stuckDays: number;
  busy?: boolean;
  dragging?: boolean;
  onSelect: () => void;
  onOpen: () => void;
  onApprove: () => void;
  onMerge: () => void;
  onDragStart: (e: React.DragEvent) => void;
  onDragEnd: () => void;
};

export const BoardCard = forwardRef<HTMLDivElement, CardProps>(function BoardCard(
  { row, selected, now, idleDays, stuckDays, busy, dragging, onSelect, onOpen, onApprove, onMerge, onDragStart, onDragEnd },
  ref,
) {
  const open = isOpen(row);
  const closed = row.state === "closed";
  const idle = isIdle(row, idleDays, now);
  const stuck = isStuck(row, stuckDays, now);
  const dot = pipelineDot(row);
  const info = row.stage_info;
  const waitingOn = info.waiting_on;
  const verdict = verdictMeta(row.latest_run?.verdict);
  const toDecide = row.finding_counts.draft;
  const actions = selected ? cardActions(row) : { approve: false, merge: false };
  const draggable = canDrag(row);
  const ageText = open
    ? `${daysSince(row.created_at, now)}d open${idle ? ` · idle ${idleFor(row, now)}d` : ""}`
    : closed
      ? `closed ${ageShort(row.closed_at ?? row.updated_at, now)} ago`
      : `merged ${ageShort(row.merged_at ?? row.updated_at, now)} ago`;

  return (
    <div
      ref={ref}
      role="option"
      aria-selected={selected}
      tabIndex={selected ? 0 : -1}
      data-mr-id={row.id}
      draggable={draggable}
      onDragStart={draggable ? onDragStart : undefined}
      onDragEnd={draggable ? onDragEnd : undefined}
      onClick={onSelect}
      onDoubleClick={onOpen}
      className={cn(
        "grid min-w-0 cursor-default select-none grid-cols-[minmax(0,1fr)] gap-[5px] rounded-[7px] border bg-surface px-[9px] py-2 text-[12.5px] outline-none",
        draggable && "cursor-grab active:cursor-grabbing",
        selected ? "border-primary ring-1 ring-primary" : "hover:border-muted-foreground/40",
        closed && "opacity-60",
        dragging && "opacity-40",
      )}
    >
      <div className="flex items-center gap-1.5 text-[11.5px] text-muted-foreground">
        <span className="font-mono">!{row.iid}</span>
        <span className="min-w-0 truncate">{row.project_name}</span>
        <span className="min-w-0 truncate">· {row.author}</span>
        <span className="ml-auto flex items-center gap-1.5">
          {stuck && (
            <span className="rounded bg-red-soft px-1 font-mono text-[10px] font-semibold uppercase leading-[1.6] text-red" title={`In this stage ${daysInStage(row, now)} days`}>
              stuck
            </span>
          )}
          <Dot tone={dot.tone} label={dot.label} />
        </span>
      </div>

      <div className={cn("line-clamp-2 font-semibold leading-[1.3]", closed && "line-through decoration-muted-foreground/50")} title={row.title}>
        {row.title}
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <span className={cn("whitespace-nowrap font-mono text-[11.5px]", idle ? "font-semibold text-red" : "text-muted-foreground")}>{ageText}</span>
        {row.behind_review && open && <span className="whitespace-nowrap text-[11px] font-medium text-orange">+ new commits</span>}
        <span className="ml-auto flex items-center gap-1">
          {row.latest_run && toDecide > 0 ? (
            <Badge tone="orange" title={`${toDecide} Warden ${toDecide === 1 ? "finding" : "findings"} to decide`}>
              {toDecide}
            </Badge>
          ) : (
            verdict && <Badge tone={verdict.tone}>{verdict.label}</Badge>
          )}
        </span>
      </div>

      {open && info.waiting_role !== "nobody" && (
        <div className="flex min-w-0 items-center gap-1.5 text-[11.5px] text-muted-foreground">
          {waitingOn.length > 0 && (
            <span className="flex -space-x-1">
              {waitingOn.slice(0, 3).map((p) => (
                <Avatar key={p} name={p} size={18} className="ring-2 ring-surface" />
              ))}
            </span>
          )}
          <span className="min-w-0 truncate">
            <b className="font-semibold text-foreground">{waitingText(info.waiting_role, waitingOn)}</b>
          </span>
          <span className={cn("ml-auto shrink-0 whitespace-nowrap font-mono", stuck && "font-semibold text-red")} title={`In this stage ${daysInStage(row, now)} days`}>
            waiting {daysInStage(row, now)}d
          </span>
        </div>
      )}

      {row.labels.length > 0 && (
        <div className="flex min-w-0 flex-wrap items-center gap-1">
          {row.labels.slice(0, 2).map((l) => (
            <span key={l} className="max-w-[140px] truncate rounded-full bg-surface-2 px-1.5 text-[10.5px] leading-[1.6] text-muted-foreground">
              {l}
            </span>
          ))}
          {row.labels.length > 2 && <span className="text-[10.5px] text-muted-foreground">+{row.labels.length - 2}</span>}
        </div>
      )}

      {(actions.approve || actions.merge) && (
        <div className="flex items-center gap-1.5 pt-0.5">
          {actions.approve && (
            <Button
              size="sm"
              variant="outline"
              className="h-6 px-2 text-[11.5px]"
              disabled={busy}
              onClick={(e) => {
                e.stopPropagation();
                onApprove();
              }}
            >
              Approve
            </Button>
          )}
          {actions.merge && (
            <Button
              size="sm"
              variant="default"
              className="h-6 px-2 text-[11.5px]"
              disabled={busy}
              onClick={(e) => {
                e.stopPropagation();
                onMerge();
              }}
            >
              Merge…
            </Button>
          )}
          <span className="ml-auto text-[10.5px] text-muted-foreground">
            <kbd className="font-mono">{actions.approve ? "A" : "M"}</kbd>
          </span>
        </div>
      )}
    </div>
  );
});
