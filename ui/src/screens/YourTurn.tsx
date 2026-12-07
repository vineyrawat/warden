// Your turn (MR workspace Phase 4): MRs whose next move is yours, grouped by why (ready to merge,
// review requested, changes requested, pipeline failed, blocked). ↑↓ moves, Enter opens.
import { useEffect, useMemo, useRef, useState } from "react";

import type { MrRow } from "@/bindings/MrRow";
import { EmptyState, ErrorBox, Loading, ScreenHeader } from "@/components/layout";
import { useMrActionRunner } from "@/components/mr/actions";
import { Avatar, StageChip, blockerText, daysSince, rowStage, turnLabel } from "@/components/mr/stage";
import { moveSelection, resolveSelection } from "@/components/inbox/inbox-logic";
import { buildTurnGroups, turnAction, turnIds } from "@/components/turn/turn-logic";
import { Button } from "@/components/ui/button";
import { useNav, type MrTab } from "@/lib/nav";
import { useWorkspaceMrs } from "@/lib/queries";
import { cn } from "@/lib/utils";

const SKIP_KEYS_IN = "input, textarea, select, [contenteditable='true'], [role=combobox], [role=radiogroup], [role=menu]";

export function YourTurnScreen() {
  const { navigate } = useNav();
  const mrsQ = useWorkspaceMrs();
  const rows = useMemo(() => mrsQ.data ?? [], [mrsQ.data]);
  const groups = useMemo(() => buildTurnGroups(rows), [rows]);
  const ids = useMemo(() => turnIds(groups), [groups]);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const rowRefs = useRef(new Map<number, HTMLDivElement>());
  const focusOnSelect = useRef(false);
  const now = Date.now();

  useEffect(() => {
    setSelectedId((id) => resolveSelection(ids, id));
  }, [ids]);

  useEffect(() => {
    if (selectedId == null || !focusOnSelect.current) return;
    focusOnSelect.current = false;
    const el = rowRefs.current.get(selectedId);
    el?.scrollIntoView({ block: "nearest" });
    el?.focus({ preventScroll: true });
  }, [selectedId]);

  const open = (id: number) => navigate({ screen: "mr", mrId: id });

  const keyState = useRef({ ids, selectedId, open });
  keyState.current = { ids, selectedId, open };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (t?.closest?.(SKIP_KEYS_IN) || t?.isContentEditable) return;
      if (t?.closest?.("[role=listbox]") && !t.closest("[data-turn-list]")) return;
      if (document.querySelector("[role=dialog], [role=alertdialog]")) return;
      const s = keyState.current;
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        focusOnSelect.current = true;
        setSelectedId(moveSelection(s.ids, s.selectedId, e.key === "ArrowDown" ? 1 : -1));
      } else if (e.key === "Enter") {
        if (s.selectedId == null || t?.closest("button, a")) return;
        e.preventDefault();
        s.open(s.selectedId);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ScreenHeader
        title="Your turn"
        meta={
          ids.length > 0 && (
            <span aria-live="polite">
              <b className="font-mono font-semibold text-foreground">{ids.length}</b> {ids.length === 1 ? "MR is" : "MRs are"} waiting on you
            </span>
          )
        }
      />
      <div className="min-h-0 flex-1 overflow-y-auto">
        {mrsQ.isLoading ? (
          <Loading label="Loading merge requests…" />
        ) : mrsQ.error ? (
          <ErrorBox error={mrsQ.error} />
        ) : groups.length === 0 ? (
          <EmptyState title="Nothing is waiting on you">MRs show up here when a review is requested from you, your MR gets feedback or a failed pipeline, or something is ready for you to merge.</EmptyState>
        ) : (
          <div data-turn-list role="listbox" aria-label="Merge requests waiting on you" className="pb-6">
            {groups.map((g) => (
              <section key={g.reason} aria-label={turnLabel(g.reason)}>
                <h2 className="sticky top-0 z-10 flex items-center gap-2 border-b bg-surface-2 px-4 py-1.5 text-xs font-semibold">
                  {turnLabel(g.reason)}
                  <span className="font-mono font-medium text-muted-foreground">{g.rows.length}</span>
                </h2>
                {g.rows.map((r) => (
                  <TurnRow
                    key={r.id}
                    rowRef={(el) => {
                      if (el) rowRefs.current.set(r.id, el);
                      else rowRefs.current.delete(r.id);
                    }}
                    row={r}
                    now={now}
                    selected={r.id === selectedId}
                    onSelect={() => setSelectedId(r.id)}
                    onOpen={(tab) => navigate(tab ? { screen: "mr", mrId: r.id, tab } : { screen: "mr", mrId: r.id })}
                  />
                ))}
              </section>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

type TurnRowProps = {
  row: MrRow;
  now: number;
  selected: boolean;
  onSelect: () => void;
  onOpen: (tab?: MrTab) => void;
  rowRef: (el: HTMLDivElement | null) => void;
};

function TurnRow({ row, now, selected, onSelect, onOpen, rowRef }: TurnRowProps) {
  const action = row.your_turn ? turnAction(row.your_turn) : null;
  const blockers = row.stage_info.blockers.slice(0, 2);
  const waiting = daysSince(row.stage_since ?? row.created_at, now);
  return (
    <div
      ref={rowRef}
      role="option"
      aria-selected={selected}
      tabIndex={selected ? 0 : -1}
      onClick={onSelect}
      onDoubleClick={() => onOpen()}
      className={cn(
        "grid cursor-default grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 border-b px-4 py-2 text-[13px] outline-none",
        selected ? "bg-brand-soft/60 shadow-[inset_2px_0_0_hsl(var(--brand))]" : "hover:bg-surface-2",
      )}
    >
      <div className="min-w-0">
        <div className="flex min-w-0 items-center gap-2">
          <span className="shrink-0 font-mono text-xs text-muted-foreground">!{row.iid}</span>
          <span className="min-w-0 truncate font-medium" title={row.title}>
            {row.title}
          </span>
        </div>
        <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
          <span className="shrink-0">{row.project_name}</span>
          <span aria-hidden>·</span>
          <Avatar name={row.author} size={16} />
          <span className="shrink-0">{row.author}</span>
          {blockers.length > 0 && (
            <>
              <span aria-hidden>·</span>
              <span className="min-w-0 truncate">{blockers.map(blockerText).join(" · ")}</span>
            </>
          )}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-2.5">
        <StageChip stage={rowStage(row)} />
        <span className="w-[74px] whitespace-nowrap text-right font-mono text-[11.5px] text-muted-foreground" title="Days in this stage">
          waiting {waiting}d
        </span>
        <div className="flex w-[180px] items-center justify-end gap-1.5">
          <Button
            size="sm"
            variant="outline"
            onClick={(e) => {
              e.stopPropagation();
              onOpen();
            }}
          >
            Open
          </Button>
          {action?.kind === "tab" && (
            <Button
              size="sm"
              variant="default"
              onClick={(e) => {
                e.stopPropagation();
                onOpen(action.tab);
              }}
            >
              {action.label}
            </Button>
          )}
          {action?.kind === "merge" && <MergeButton row={row} label={action.label} />}
        </div>
      </div>
    </div>
  );
}

/** "Merge…" with its own action runner, so the merge dialog is bound to this row. */
function MergeButton({ row, label }: { row: MrRow; label: string }) {
  const runner = useMrActionRunner(row);
  return (
    <>
      <Button
        size="sm"
        variant="default"
        disabled={runner.busy}
        onClick={(e) => {
          e.stopPropagation();
          runner.request({ type: "merge", squash: true, delete_branch: true, when_pipeline_succeeds: false });
        }}
      >
        {label}
      </Button>
      {/* Dialogs portal out of the row; stop their clicks from reaching the row's handlers. */}
      <span className="contents" onClick={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()}>
        {runner.dialogs}
      </span>
    </>
  );
}
