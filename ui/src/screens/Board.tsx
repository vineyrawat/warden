// Board (MR workspace Phase 4): every MR in a watched project, one column per stage. Filters for
// scope, project, person, label and text. Arrows move the selection, Enter / double-click opens
// the MR page, A approves and M merges (both ask first). Only Draft ↔ Needs review can be dragged.
import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { Search, X } from "lucide-react";

import type { MrRow } from "@/bindings/MrRow";
import type { MrStage } from "@/bindings/MrStage";
import { BoardCard } from "@/components/board/card";
import {
  DEFAULT_BOARD_FILTERS,
  DRAG_HINT,
  SCOPES,
  arrowOf,
  buildColumns,
  columnOf,
  columnTitle,
  dropAction,
  filterBoard,
  filtersFromRoute,
  isDefaultBoardFilters,
  isOpen,
  keepSelection,
  labelsOf,
  moveOnBoard,
  peopleOf,
  type BoardFilters,
} from "@/components/board/board-logic";
import { EmptyState, ErrorBox, Loading, ScreenHeader } from "@/components/layout";
import { actionDoneLabel, useMrActionRunner } from "@/components/mr/actions";
import { StageChip, stageLabel } from "@/components/mr/stage";
import { Segmented } from "@/components/segmented";
import { DEFAULT_DONE, DONE_OPTIONS, doneSpan, passesDone, type DoneWindow } from "@/components/mr/done-filter";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useNav, type BoardFilter } from "@/lib/nav";
import { BOARD_DAYS, useMrAction, useProjects, useSettings, useWorkspaceMrs } from "@/lib/queries";
import { cn } from "@/lib/utils";

const ALL = "__all";
const SKIP_KEYS_IN = "input, textarea, select, [contenteditable='true'], [role=combobox], [role=radiogroup], [role=menu]";

function useNow(intervalMs: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(t);
  }, [intervalMs]);
  return now;
}

type Drag = { id: number; from: MrStage };

export function BoardScreen({ filter }: { filter?: BoardFilter }) {
  const { navigate } = useNav();
  const now = useNow(60_000);
  const mrsQ = useWorkspaceMrs();
  const projectsQ = useProjects();
  const settings = useSettings().data;
  const idleDays = settings?.idle_days ?? 3;
  const stuckDays = settings?.stuck_days ?? 7;
  const mutation = useMrAction();

  const [filters, setFilters] = useState<BoardFilters>(() => filtersFromRoute(filter));
  // Open MRs only until merged / closed ones are asked for.
  const [done, setDone] = useState<DoneWindow>(DEFAULT_DONE);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  const [overCol, setOverCol] = useState<MrStage | null>(null);
  const cardRefs = useRef(new Map<number, HTMLDivElement>());
  const searchRef = useRef<HTMLInputElement>(null);
  const focusOnSelect = useRef(false);

  // A new route filter (People → board, sidebar) replaces the current one.
  const routeKey = `${filter?.scope ?? ""}|${filter?.person ?? ""}|${filter?.projectId ?? ""}`;
  useEffect(() => {
    setFilters(filtersFromRoute(filter));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [routeKey]);

  const rows = useMemo(() => mrsQ.data ?? [], [mrsQ.data]);
  const filtered = useMemo(() => filterBoard(rows, filters).filter((r) => passesDone(r, done, now)), [rows, filters, done, now]);
  const columns = useMemo(() => {
    const cols = buildColumns(filtered);
    return done === "open" ? cols.filter((c) => c.key !== "merged") : cols;
  }, [filtered, done]);
  const people = useMemo(() => {
    const p = peopleOf(rows);
    return filters.person && !p.some((x) => x.toLowerCase() === filters.person!.toLowerCase()) ? [filters.person, ...p] : p;
  }, [rows, filters.person]);
  const labels = useMemo(() => {
    const l = labelsOf(rows);
    return filters.label && !l.includes(filters.label) ? [filters.label, ...l] : l;
  }, [rows, filters.label]);
  const projects = useMemo(() => {
    const list = (projectsQ.data ?? []).map((p) => ({ id: p.id, name: p.name }));
    for (const r of rows) if (!list.some((p) => p.id === r.project_id)) list.push({ id: r.project_id, name: r.project_name });
    return list.sort((a, b) => a.name.localeCompare(b.name));
  }, [projectsQ.data, rows]);

  // Drop the selection when its card is filtered out or leaves the board.
  useEffect(() => {
    setSelectedId((id) => keepSelection(columns, id));
  }, [columns]);

  const selected: MrRow | null = useMemo(() => (selectedId == null ? null : filtered.find((r) => r.id === selectedId) ?? null), [filtered, selectedId]);
  const runner = useMrActionRunner(selected);

  // Keep the keyboard-selected card in view and focused.
  useEffect(() => {
    if (selectedId == null || !focusOnSelect.current) return;
    focusOnSelect.current = false;
    const el = cardRefs.current.get(selectedId);
    el?.scrollIntoView({ block: "nearest", inline: "nearest" });
    el?.focus({ preventScroll: true });
  }, [selectedId]);

  const open = (id: number) => navigate({ screen: "mr", mrId: id });

  // ←→↑↓ move, Enter opens, A approves, M merges, / focuses the filter.
  const keyState = useRef({ columns, selected, runner, open });
  keyState.current = { columns, selected, runner, open };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (t?.closest?.(SKIP_KEYS_IN) || t?.isContentEditable) return;
      // Popover lists (Select menus) handle their own arrows; the board's columns are listboxes too.
      if (t?.closest?.("[role=listbox]") && !t.closest("[data-board]")) return;
      if (document.querySelector("[role=dialog], [role=alertdialog]")) return;
      const s = keyState.current;
      const arrow = arrowOf(e.key);
      if (arrow) {
        e.preventDefault();
        focusOnSelect.current = true;
        setSelectedId((id) => moveOnBoard(s.columns, id, arrow));
        return;
      }
      if (e.key === "/") {
        e.preventDefault();
        searchRef.current?.focus();
        return;
      }
      const row = s.selected;
      if (!row) return;
      if (e.key === "Enter") {
        if (t?.closest("button, a")) return;
        e.preventDefault();
        s.open(row.id);
      } else if ((e.key === "a" || e.key === "A") && isOpen(row)) {
        e.preventDefault();
        s.runner.request({ type: "approve" });
      } else if ((e.key === "m" || e.key === "M") && isOpen(row)) {
        e.preventDefault();
        s.runner.request({ type: "merge", squash: true, delete_branch: true, when_pipeline_succeeds: false });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const endDrag = () => {
    setDrag(null);
    setOverCol(null);
  };

  const onDrop = (to: MrStage) => {
    const d = drag;
    endDrag();
    if (!d) return;
    const action = dropAction(d.from, to);
    const row = rows.find((r) => r.id === d.id);
    if (!action || !row) return;
    mutation.mutate({ mrId: row.id, action, label: actionDoneLabel(action, row.iid) });
  };

  const set = (patch: Partial<BoardFilters>) => setFilters((f) => ({ ...f, ...patch }));
  const total = rows.length;
  const shown = filtered.length;
  const openCount = filtered.filter(isOpen).length;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ScreenHeader
        title="Board"
        meta={
          <span aria-live="polite">
            <b className="font-mono font-semibold text-foreground">{openCount}</b> open
            {done !== "open" && (
              <span>
                {" "}
                · <b className="font-mono font-semibold text-foreground">{shown - openCount}</b> merged or closed {doneSpan(done)}
              </span>
            )}
          </span>
        }
      />

      <div className="flex flex-wrap items-center gap-2 border-b bg-surface px-4 py-2">
        <Segmented label="Scope" options={SCOPES} value={filters.scope} onChange={(scope) => set({ scope })} />
        <Segmented label="Merged and closed" options={DONE_OPTIONS} value={done} onChange={setDone} />
        <Select value={filters.projectId == null ? ALL : String(filters.projectId)} onValueChange={(v) => set({ projectId: v === ALL ? null : Number(v) })}>
          <SelectTrigger className="h-7 w-[150px] rounded-full font-mono text-[11.5px]" aria-label="Project">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={ALL}>All projects</SelectItem>
            {projects.map((p) => (
              <SelectItem key={p.id} value={String(p.id)}>
                {p.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Select value={filters.person ?? ALL} onValueChange={(v) => set({ person: v === ALL ? null : v })}>
          <SelectTrigger className="h-7 w-[150px] rounded-full font-mono text-[11.5px]" aria-label="Person (author, assignee or reviewer)">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={ALL}>Anyone</SelectItem>
            {people.map((p) => (
              <SelectItem key={p} value={p}>
                {p}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Select value={filters.label ?? ALL} onValueChange={(v) => set({ label: v === ALL ? null : v })}>
          <SelectTrigger className="h-7 w-[140px] rounded-full font-mono text-[11.5px]" aria-label="Label">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={ALL}>Any label</SelectItem>
            {labels.map((l) => (
              <SelectItem key={l} value={l}>
                {l}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <div className="relative w-[220px]">
          <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden />
          <Input
            ref={searchRef}
            value={filters.query}
            onChange={(e) => set({ query: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                if (filters.query) set({ query: "" });
                else e.currentTarget.blur();
              }
            }}
            placeholder="Filter title, !iid, branch, label"
            aria-label="Filter merge requests"
            className="pl-7 font-sans"
          />
        </div>
        {!isDefaultBoardFilters(filters) && (
          <button type="button" className="inline-flex items-center gap-1 rounded text-xs text-primary hover:underline" onClick={() => setFilters(DEFAULT_BOARD_FILTERS)}>
            <X className="h-3 w-3" aria-hidden />
            Clear filters
          </button>
        )}
        <span className="ml-auto hidden text-2xs text-muted-foreground lg:inline">
          <kbd className="font-mono">←→↑↓</kbd> move · <kbd className="font-mono">Enter</kbd> open · <kbd className="font-mono">A</kbd> approve · <kbd className="font-mono">M</kbd> merge
        </span>
      </div>

      {drag && (
        <div role="status" className="border-b bg-brand-soft px-4 py-1.5 text-xs text-brand">
          {DRAG_HINT}
        </div>
      )}

      {mrsQ.isLoading ? (
        <Loading label="Loading merge requests…" />
      ) : mrsQ.error ? (
        <ErrorBox error={mrsQ.error} />
      ) : total === 0 ? (
        <EmptyState title="No merge requests yet">Open MRs from your watched projects show up here, with merged and closed ones from the last {BOARD_DAYS} days.</EmptyState>
      ) : (
        <div className="min-h-0 flex-1 overflow-x-auto overflow-y-hidden bg-surface-2">
          <div data-board className="grid h-full gap-2.5 p-3" style={{ gridTemplateColumns: `repeat(${columns.length}, minmax(208px, 1fr))` }}>
            {columns.map((col) => {
              const allowed = drag ? dropAction(drag.from, col.key) != null : false;
              const isSource = drag?.from === col.key;
              const blocked = !!drag && !allowed && !isSource;
              const over = overCol === col.key;
              return (
                <section
                  key={col.key}
                  aria-label={columnTitle(col.key, stageLabel)}
                  className={cn(
                    "flex min-h-0 flex-col rounded-lg border border-transparent transition-colors",
                    allowed && "border-dashed border-primary/60 bg-brand-soft/40",
                    allowed && over && "border-primary bg-brand-soft",
                    blocked && over && "cursor-not-allowed border-dashed border-red/40",
                  )}
                  onDragOver={(e) => {
                    if (!drag) return;
                    if (overCol !== col.key) setOverCol(col.key);
                    if (allowed) {
                      e.preventDefault();
                      e.dataTransfer.dropEffect = "move";
                    } else {
                      e.dataTransfer.dropEffect = "none";
                    }
                  }}
                  onDragLeave={(e) => {
                    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOverCol((c) => (c === col.key ? null : c));
                  }}
                  onDrop={(e) => {
                    e.preventDefault();
                    onDrop(col.key);
                  }}
                >
                  <h2 className="m-0.5 mb-2 flex items-center gap-1.5 px-0.5 text-[12.5px] font-semibold">
                    <StageChip stage={col.key} />
                    {col.key === "merged" && <span className="text-[11.5px] font-medium text-muted-foreground">/ closed</span>}
                    <span className="font-mono font-medium text-muted-foreground">{col.rows.length}</span>
                  </h2>
                  {blocked && over && <div className="mx-1 mb-2 rounded-md bg-red-soft px-2 py-1 text-[11px] text-red">Can't move here. Approve and merge from the card's buttons.</div>}
                  <div role="listbox" aria-label={`${columnTitle(col.key, stageLabel)} merge requests`} className="min-h-0 flex-1 space-y-2 overflow-y-auto px-0.5 pb-2">
                    {col.rows.length === 0 ? (
                      <div className="px-1 py-4 text-center text-xs text-muted-foreground/60">No MRs</div>
                    ) : (
                      col.rows.map((r) => (
                        <BoardCard
                          key={r.id}
                          ref={(el) => {
                            if (el) cardRefs.current.set(r.id, el);
                            else cardRefs.current.delete(r.id);
                          }}
                          row={r}
                          selected={r.id === selectedId}
                          now={now}
                          idleDays={idleDays}
                          stuckDays={stuckDays}
                          busy={runner.busy || mutation.isPending}
                          dragging={drag?.id === r.id}
                          onSelect={() => setSelectedId(r.id)}
                          onOpen={() => open(r.id)}
                          onApprove={() => runner.request({ type: "approve" })}
                          onMerge={() => runner.request({ type: "merge", squash: true, delete_branch: true, when_pipeline_succeeds: false })}
                          onDragStart={(e) => {
                            e.dataTransfer.effectAllowed = "move";
                            e.dataTransfer.setData("text/plain", String(r.id));
                            setSelectedId(r.id);
                            setDrag({ id: r.id, from: columnOf(r) });
                          }}
                          onDragEnd={endDrag}
                        />
                      ))
                    )}
                  </div>
                </section>
              );
            })}
          </div>
        </div>
      )}

      <Fragment key={selectedId ?? "none"}>{runner.dialogs}</Fragment>
    </div>
  );
}
