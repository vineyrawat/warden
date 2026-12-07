// People: who has what, and for how long. One row per person in watched projects; "Waiting on
// them" counts MRs whose next move is theirs. Clicking a row filters the board to that person.
import { useMemo, useState } from "react";

import { EmptyState, ErrorBox, Loading, ScreenHeader } from "@/components/layout";
import { hoursShort } from "@/components/mr/stage";
import {
  DEFAULT_PEOPLE_SORT,
  DEFAULT_PEOPLE_WINDOW,
  nextSort,
  PEOPLE_WINDOWS,
  peopleSummary,
  sortPeople,
  type PeopleSort,
  type PeopleWindow,
} from "@/components/people/people-logic";
import { PeopleTable } from "@/components/people/people-table";
import { Segmented } from "@/components/segmented";
import { useNav } from "@/lib/nav";
import { usePeople, useSettings } from "@/lib/queries";
import { cn } from "@/lib/utils";

function Stat({ label, value, hint, tone }: { label: string; value: React.ReactNode; hint?: string; tone?: "orange" | "red" }) {
  return (
    <div className="min-w-[170px] rounded-lg border bg-card px-3 py-2" title={hint}>
      <div className="font-mono text-2xs uppercase tracking-[0.05em] text-muted-foreground">{label}</div>
      <div className={cn("mt-0.5 font-mono text-[18px] font-semibold leading-tight", tone === "orange" && "text-orange", tone === "red" && "text-red")}>{value}</div>
    </div>
  );
}

export function PeopleScreen() {
  const { navigate } = useNav();
  const [win, setWin] = useState<PeopleWindow>(DEFAULT_PEOPLE_WINDOW);
  const [sort, setSort] = useState<PeopleSort>(DEFAULT_PEOPLE_SORT);
  const days = Number(win);
  const q = usePeople(days);
  const settings = useSettings().data;
  const idleDays = settings?.idle_days ?? 3;
  const stuckDays = settings?.stuck_days ?? 7;
  const now = q.dataUpdatedAt || Date.now();

  const people = useMemo(() => q.data ?? [], [q.data]);
  const sorted = useMemo(() => sortPeople(people, sort, now), [people, sort, now]);
  const summary = useMemo(() => peopleSummary(people, idleDays, now), [people, idleDays, now]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ScreenHeader title="People" meta={<span>Who has what, and for how long · click a row to filter the board</span>} />
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-4 py-2.5">
        <span className="text-xs text-muted-foreground">Merge stats over</span>
        <Segmented label="Merge stats window" options={PEOPLE_WINDOWS} value={win} onChange={setWin} />
        <div className="ml-auto text-xs text-muted-foreground">
          <b className="font-mono font-semibold text-foreground">{people.length}</b> {people.length === 1 ? "person" : "people"}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {q.isLoading ? (
          <Loading />
        ) : q.error ? (
          <ErrorBox error={q.error} />
        ) : people.length === 0 ? (
          <EmptyState title="No people yet">Authors, assignees and reviewers of MRs in watched projects appear here.</EmptyState>
        ) : (
          <>
            <div className="flex flex-wrap gap-2.5 px-4 pb-1 pt-3">
              <Stat
                label="MRs waiting on someone"
                value={summary.waitingMrs}
                hint="Open MRs whose next move belongs to a person (each MR counted once)"
              />
              <Stat
                label={`Oldest wait > ${idleDays}d`}
                value={
                  <>
                    {summary.overIdle} <span className="text-xs font-normal text-muted-foreground">{summary.overIdle === 1 ? "person" : "people"}</span>
                  </>
                }
                tone={summary.overIdle > 0 ? "orange" : undefined}
                hint={`People with an MR that has waited on them longer than ${idleDays} days (Settings → idle days)`}
              />
              <Stat
                label={`Team median to merge (${days}d)`}
                value={
                  <>
                    {hoursShort(summary.medianMergeHours)}{" "}
                    <span className="text-xs font-normal text-muted-foreground">
                      {summary.merged} merged
                    </span>
                  </>
                }
                hint="Each person's median weighted by how many MRs they merged"
              />
            </div>
            <div className="pt-2">
              <PeopleTable
                people={sorted}
                sort={sort}
                onSort={(k) => setSort((s) => nextSort(s, k))}
                windowDays={days}
                stuckDays={stuckDays}
                now={now}
                onPerson={(person) => navigate({ screen: "board", filter: { person } })}
                onMr={(mrId) => navigate({ screen: "mr", mrId })}
              />
            </div>
          </>
        )}
      </div>
    </div>
  );
}
