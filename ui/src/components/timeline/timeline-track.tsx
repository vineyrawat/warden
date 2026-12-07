// Timeline pieces: the day axis, one MR row (label · track · days open + flags), and the legend.
import type { TimelineRow as Row } from "@/bindings/TimelineRow";
import { stageColor, stageLabel } from "@/components/mr/stage";
import { Tip } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { axisTicks, daysShort, LEGEND_STAGES, markTitle, mergedPct, pctAt, rowFlags, rowStartPct, spanBox } from "./timeline-logic";

/** Shared grid: label column, track, right column. */
export const GRID = "grid grid-cols-[260px_minmax(0,1fr)_150px] items-center gap-3";

/** Vertical day gridlines behind a track. */
function dayGrid(days: number): React.CSSProperties {
  const step = 100 / Math.max(1, days);
  return {
    backgroundImage: `repeating-linear-gradient(90deg, transparent 0 calc(${step}% - 1px), hsl(var(--border)) calc(${step}% - 1px) ${step}%)`,
  };
}

export function TimelineAxis({ days }: { days: number }) {
  const ticks = axisTicks(days);
  return (
    <div className={cn(GRID, "sticky top-0 z-10 border-b bg-surface px-4 py-1.5")}>
      <span className="font-mono text-2xs uppercase tracking-[0.05em] text-muted-foreground">Merge request</span>
      <div className="relative h-4 font-mono text-2xs text-muted-foreground" aria-hidden>
        {ticks.map((t) => (
          <span
            key={t.label}
            className={cn("absolute top-0 whitespace-nowrap", t.pct === 0 ? "" : t.pct === 100 ? "-translate-x-full font-semibold text-foreground" : "-translate-x-1/2")}
            style={{ left: `${t.pct}%` }}
          >
            {t.label}
          </span>
        ))}
      </div>
      <span className="text-right font-mono text-2xs uppercase tracking-[0.05em] text-muted-foreground">Open</span>
    </div>
  );
}

export function TimelineMrRow({
  row,
  days,
  start,
  now,
  idleDays,
  stuckDays,
  onOpen,
}: {
  row: Row;
  days: number;
  start: number;
  now: number;
  idleDays: number;
  stuckDays: number;
  onOpen: (mrId: number) => void;
}) {
  const flags = rowFlags(row, idleDays, stuckDays);
  const done = mergedPct(row, start, now);
  const edge = row.partial ? rowStartPct(row, start, now) : null;
  const open = row.state === "opened" && !row.ended_at;
  return (
    <div
      role="button"
      tabIndex={0}
      onClick={() => onOpen(row.mr_id)}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onOpen(row.mr_id);
        }
      }}
      className={cn(GRID, "cursor-pointer border-b px-4 py-[5px] text-[12.5px] hover:bg-surface-2 focus-visible:bg-surface-2 focus-visible:outline-none")}
    >
      <div className="min-w-0">
        <div className="flex min-w-0 items-baseline gap-1.5">
          <span className="shrink-0 font-mono text-xs text-muted-foreground">!{row.iid}</span>
          <span className={cn("truncate", !open && "text-muted-foreground")} title={row.title}>
            {row.title}
          </span>
        </div>
        <div className="truncate text-2xs text-muted-foreground">
          {row.project_name} · {row.author}
          {row.state === "closed" && " · closed"}
        </div>
      </div>

      <div className="relative h-[18px] rounded-[3px]" style={dayGrid(days)}>
        {row.segments.map((s, i) => {
          const b = spanBox(s.from, s.to, start, now);
          if (!b) return null;
          return (
            <span
              key={i}
              className="absolute top-[3px] h-3 rounded-[2px]"
              style={{ left: `${b.left}%`, width: `max(${b.width}%, 2px)`, background: stageColor(s.stage) }}
              title={stageLabel(s.stage)}
            />
          );
        })}
        {edge != null && (
          <span
            className="absolute top-0 h-[18px] border-l-2 border-dashed border-muted-foreground"
            style={{ left: `${edge}%` }}
            title="history before Warden watched is partial"
          />
        )}
        {row.marks.map((m, i) => {
          const left = pctAt(m.at, start, now);
          if (left == null) return null;
          return (
            <Tip key={i} content={markTitle(m)}>
              <span
                className="absolute top-0 h-[18px] w-[5px] -translate-x-1/2 cursor-default"
                style={{ left: `${left}%` }}
                onClick={(e) => e.stopPropagation()}
                aria-label={markTitle(m)}
              >
                <span className="absolute left-1/2 top-[1px] h-4 w-[2px] -translate-x-1/2 bg-foreground opacity-55" />
              </span>
            </Tip>
          );
        })}
        {done != null && (
          <span
            className="absolute top-1/2 -translate-y-1/2 pl-0.5 text-[11px] font-semibold leading-none text-green"
            style={{ left: `${done}%` }}
            title={`Merged ${row.ended_at ? new Date(row.ended_at).toLocaleString() : ""}`}
          >
            ✓
          </span>
        )}
      </div>

      <div className="flex min-w-0 flex-col items-end gap-0.5 text-right">
        <span className="font-mono text-xs">{daysShort(row.open_days)}</span>
        {(flags.idle != null || flags.stuck) && (
          <div className="flex flex-wrap justify-end gap-1">
            {flags.idle != null && <span className="rounded-full bg-orange-soft px-1.5 text-2xs font-medium text-orange">idle {flags.idle}d</span>}
            {flags.stuck && (
              <span className="truncate rounded-full bg-red-soft px-1.5 text-2xs font-medium text-red" title={`Stuck in ${stageLabel(flags.stuck.stage)} for ${flags.stuck.days} days`}>
                stuck in {stageLabel(flags.stuck.stage).toLowerCase()} {flags.stuck.days}d
              </span>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

/** The "now" line drawn over the whole track column. */
export function NowLine() {
  return (
    <div className={cn(GRID, "pointer-events-none absolute inset-0 z-[1] px-4")} aria-hidden>
      <span />
      <div className="relative h-full">
        <span className="absolute right-0 top-0 h-full w-px bg-brand" />
      </div>
      <span />
    </div>
  );
}

export function TimelineLegend() {
  return (
    <div className="flex flex-wrap items-center gap-3.5 text-xs text-muted-foreground">
      {LEGEND_STAGES.map((s) => (
        <span key={s} className="inline-flex items-center gap-1.5">
          <i className="inline-block h-2 w-3 rounded-[2px]" style={{ background: stageColor(s) }} />
          {stageLabel(s)}
        </span>
      ))}
      <span className="inline-flex items-center gap-1.5">
        <i className="inline-block h-3 w-[2px] bg-foreground opacity-55" />
        Push or review
      </span>
      <span className="inline-flex items-center gap-1.5">
        <i className="inline-block h-3 border-l-2 border-dashed border-muted-foreground" />
        Partial history
      </span>
    </div>
  );
}
