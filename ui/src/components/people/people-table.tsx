// People table: load and wait per person, sortable by any column. Row click filters the board to
// that person; the !iid links open the MR page.
import { ArrowDown, ArrowUp } from "lucide-react";

import type { PersonStats } from "@/bindings/PersonStats";
import { ageShort, Avatar, hoursShort } from "@/components/mr/stage";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { cn } from "@/lib/utils";
import { waitDays, waitingPreview, type PeopleSort, type PeopleSortKey } from "./people-logic";

type Col = { key: PeopleSortKey; label: string; numeric?: boolean; title?: string };

export function peopleColumns(windowDays: number): Col[] {
  return [
    { key: "person", label: "Person" },
    { key: "authored", label: "Authored open", numeric: true, title: "Open MRs they authored" },
    { key: "assigned", label: "Assigned", numeric: true, title: "Open MRs assigned to them" },
    { key: "reviews", label: "Reviews pending", numeric: true, title: "Open MRs where they review and haven't approved" },
    { key: "waiting", label: "Waiting on them", title: "Open MRs whose next move is theirs" },
    { key: "oldest", label: "Oldest wait", numeric: true, title: "How long the oldest MR has waited on them" },
    { key: "merged", label: `Merged (${windowDays}d)`, numeric: true, title: `Their MRs merged in the last ${windowDays} days` },
    { key: "median", label: "Median to merge", numeric: true, title: `Median time from opening to merge, last ${windowDays} days` },
  ];
}

function Num({ n }: { n: number }) {
  return <span className={cn("font-mono", n === 0 && "text-muted-foreground")}>{n}</span>;
}

export function PeopleTable({
  people,
  sort,
  onSort,
  windowDays,
  stuckDays,
  now,
  onPerson,
  onMr,
}: {
  people: PersonStats[];
  sort: PeopleSort;
  onSort: (k: PeopleSortKey) => void;
  windowDays: number;
  stuckDays: number;
  now: number;
  onPerson: (username: string) => void;
  onMr: (mrId: number) => void;
}) {
  const cols = peopleColumns(windowDays);
  return (
    <Table>
      <TableHeader>
        <TableRow>
          {cols.map((c) => {
            const on = sort.key === c.key;
            return (
              <TableHead
                key={c.key}
                aria-sort={on ? (sort.dir === "asc" ? "ascending" : "descending") : "none"}
                className={cn("whitespace-nowrap", c.numeric && "text-right", c.key === "person" && "pl-4", c.key === "median" && "pr-4")}
              >
                <button
                  type="button"
                  title={c.title}
                  onClick={() => onSort(c.key)}
                  className={cn("inline-flex items-center gap-1 uppercase hover:text-foreground", on && "text-foreground")}
                >
                  {c.label}
                  {on && (sort.dir === "asc" ? <ArrowUp className="h-3 w-3" aria-hidden /> : <ArrowDown className="h-3 w-3" aria-hidden />)}
                </button>
              </TableHead>
            );
          })}
        </TableRow>
      </TableHeader>
      <TableBody>
        {people.map((p) => {
          const { shown, more } = waitingPreview(p.waiting_on_them);
          const wd = waitDays(p, now);
          const stuck = wd != null && wd > stuckDays;
          return (
            <TableRow
              key={p.username}
              tabIndex={0}
              onClick={() => onPerson(p.username)}
              onKeyDown={(e) => {
                if (e.target !== e.currentTarget) return;
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onPerson(p.username);
                }
              }}
              title={`Show ${p.username}'s MRs on the board`}
              className="cursor-pointer hover:bg-surface-2 focus-visible:bg-surface-2 focus-visible:outline-none"
            >
              <TableCell className="py-2 pl-4">
                <span className="inline-flex min-w-0 items-center gap-2">
                  <Avatar name={p.username} />
                  <span className="truncate font-medium">{p.username}</span>
                </span>
              </TableCell>
              <TableCell className="py-2 text-right">
                <Num n={p.authored_open} />
              </TableCell>
              <TableCell className="py-2 text-right">
                <Num n={p.assigned_open} />
              </TableCell>
              <TableCell className="py-2 text-right">
                <Num n={p.reviewing_open} />
              </TableCell>
              <TableCell className="py-2">
                <span className="inline-flex flex-wrap items-center gap-1.5">
                  <span className={cn("min-w-[1.5ch] font-mono", p.waiting_on_them.length === 0 ? "text-muted-foreground" : "font-semibold")}>
                    {p.waiting_on_them.length}
                  </span>
                  {shown.map((r) => (
                    <button
                      key={r.mr_id}
                      type="button"
                      title={`${r.project_name} · ${r.title}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        onMr(r.mr_id);
                      }}
                      onKeyDown={(e) => e.stopPropagation()}
                      className="rounded font-mono text-xs text-primary hover:underline"
                    >
                      !{r.iid}
                    </button>
                  ))}
                  {more > 0 && <span className="font-mono text-xs text-muted-foreground">+{more}</span>}
                </span>
              </TableCell>
              <TableCell className="whitespace-nowrap py-2 text-right">
                {p.oldest_wait_since ? (
                  <span className={cn("font-mono", stuck ? "font-semibold text-red" : "")} title={new Date(p.oldest_wait_since).toLocaleString()}>
                    {ageShort(p.oldest_wait_since, now)}
                  </span>
                ) : (
                  <span className="text-muted-foreground">—</span>
                )}
              </TableCell>
              <TableCell className="py-2 text-right">
                <Num n={p.merged} />
              </TableCell>
              <TableCell className="whitespace-nowrap py-2 pr-4 text-right font-mono">
                <span className={cn(p.median_merge_hours == null && "text-muted-foreground")}>{hoursShort(p.median_merge_hours)}</span>
              </TableCell>
            </TableRow>
          );
        })}
      </TableBody>
    </Table>
  );
}
