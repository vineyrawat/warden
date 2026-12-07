// Timeline: how long each MR lived and where it waited. One row per MR over the window, bars
// coloured by stage, ticks for pushes and reviews, days open and idle/stuck flags on the right.
import { useMemo, useState } from "react";
import { Search } from "lucide-react";

import { EmptyState, ErrorBox, Loading, ScreenHeader } from "@/components/layout";
import { Segmented } from "@/components/segmented";
import { DEFAULT_DONE, DONE_OPTIONS, doneSpan, passesDone, type DoneWindow } from "@/components/mr/done-filter";
import { Input } from "@/components/ui/input";
import {
  DEFAULT_WINDOW,
  GROUP_OPTIONS,
  groupTimeline,
  matchesTimeline,
  sortTimeline,
  windowStart,
  WINDOW_OPTIONS,
  type TimelineGroupBy,
  type TimelineWindow,
} from "@/components/timeline/timeline-logic";
import { GRID, NowLine, TimelineAxis, TimelineLegend, TimelineMrRow } from "@/components/timeline/timeline-track";
import { useNav } from "@/lib/nav";
import { useSettings, useTimeline } from "@/lib/queries";
import { cn } from "@/lib/utils";

export function TimelineScreen() {
  const { navigate } = useNav();
  const [win, setWin] = useState<TimelineWindow>(DEFAULT_WINDOW);
  const [groupBy, setGroupBy] = useState<TimelineGroupBy>("mr");
  const [query, setQuery] = useState("");
  // Open MRs only until merged / closed ones are asked for.
  const [done, setDone] = useState<DoneWindow>(DEFAULT_DONE);
  const days = Number(win);
  const q = useTimeline(days);
  const settings = useSettings().data;
  const idleDays = settings?.idle_days ?? 3;
  const stuckDays = settings?.stuck_days ?? 7;

  // The backend clips segments to its own "now"; use the fetch time so bars meet the now line.
  const now = q.dataUpdatedAt || Date.now();
  const start = windowStart(now, days);

  const all = useMemo(() => q.data ?? [], [q.data]);
  const shownAll = useMemo(() => all.filter((r) => passesDone(r, done, now)), [all, done, now]);
  const hiddenDone = all.length - shownAll.length;
  const filtered = useMemo(() => sortTimeline(shownAll.filter((r) => matchesTimeline(r, query))), [shownAll, query]);
  const groups = useMemo(() => groupTimeline(filtered, groupBy), [filtered, groupBy]);
  const openCount = useMemo(() => filtered.filter((r) => r.state === "opened" && !r.ended_at).length, [filtered]);

  const open = (mrId: number) => navigate({ screen: "mr", mrId });

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ScreenHeader
        title="Timeline"
        meta={<span>How long each MR lived and where it waited · click a row to open it</span>}
      />
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-4 py-2.5">
        <div className="relative w-[240px]">
          <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query) {
                e.preventDefault();
                setQuery("");
              }
            }}
            placeholder="Filter title, !iid, author, project"
            aria-label="Filter merge requests"
            className="pl-7 font-sans"
          />
        </div>
        <Segmented label="Window" options={WINDOW_OPTIONS} value={win} onChange={setWin} />
        <Segmented label="Group" options={GROUP_OPTIONS} value={groupBy} onChange={setGroupBy} />
        <Segmented
          label="Merged and closed"
          options={DONE_OPTIONS}
          value={done}
          onChange={(d) => {
            setDone(d);
            // "+ 30 days" on a 14-day chart would hide most of them: widen the chart to fit.
            if (d !== "open" && Number(d) > days) setWin(d === "7" ? "7" : "30");
          }}
        />
        <div className="ml-auto text-xs text-muted-foreground" aria-live="polite">
          <b className="font-mono font-semibold text-foreground">{filtered.length}</b> {filtered.length === 1 ? "MR" : "MRs"}
          {filtered.length > 0 && (
            <span>
              {" "}
              · <b className="font-mono font-semibold text-foreground">{openCount}</b> open
            </span>
          )}
          {filtered.length !== shownAll.length && <span> of {shownAll.length}</span>}
          {done !== "open" && filtered.length > openCount && <span> · {filtered.length - openCount} merged or closed {doneSpan(done)}</span>}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto bg-surface">
        {q.isLoading ? (
          <Loading />
        ) : q.error ? (
          <ErrorBox error={q.error} />
        ) : all.length === 0 ? (
          <EmptyState title={`No merge requests in the last ${days} days`}>
            MRs from watched projects appear here once Warden has seen them.
            {days < 30 && (
              <>
                {" "}
                <button type="button" className="text-primary hover:underline" onClick={() => setWin("30")}>
                  Show 30 days
                </button>
              </>
            )}
          </EmptyState>
        ) : shownAll.length === 0 ? (
          <EmptyState title="No open merge requests">
            {hiddenDone > 0 && (
              <button type="button" className="text-primary hover:underline" onClick={() => setDone("7")}>
                Show {hiddenDone} merged or closed
              </button>
            )}
          </EmptyState>
        ) : filtered.length === 0 ? (
          <EmptyState title="No merge requests match this filter">
            <button type="button" className="text-primary hover:underline" onClick={() => setQuery("")}>
              Clear filter
            </button>
          </EmptyState>
        ) : (
          <>
            <TimelineAxis days={days} />
            <div className="relative">
              <NowLine />
              {groups.map((g) => (
                <div key={g.key} role="group" aria-label={g.label ?? "Merge requests"}>
                  {g.label != null && (
                    <div className={cn(GRID, "border-b bg-surface-2 px-4 py-1 text-xs")}>
                      <span className="min-w-0 truncate font-semibold">
                        {g.label} <span className="font-mono font-normal text-muted-foreground">{g.rows.length}</span>
                      </span>
                      <span />
                      <span />
                    </div>
                  )}
                  {g.rows.map((r) => (
                    <TimelineMrRow key={r.mr_id} row={r} days={days} start={start} now={now} idleDays={idleDays} stuckDays={stuckDays} onOpen={open} />
                  ))}
                </div>
              ))}
            </div>
            <div className="px-4 py-3">
              <TimelineLegend />
            </div>
          </>
        )}
      </div>
    </div>
  );
}
