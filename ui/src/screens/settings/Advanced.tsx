// Advanced pane: posting pause, MR status default, updates, data folder, worktree root and the MCP
// endpoint.
import { useState } from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { Loading } from "@/components/layout";
import { Segmented } from "@/components/segmented";
import { MR_STATUS_LABEL } from "@/components/guardrails/logic";
import type { MrStatusMode } from "@/bindings/MrStatusMode";
import * as api from "@/lib/api";
import { errorMessage, useSaveSettings, useSetPostingPaused, useSettings, useUsage } from "@/lib/queries";
import { announceUpdate, findUpdate } from "@/lib/updater";
import { CopyButton, Kv, Pane, PaneColumn, PaneNote } from "./shared";

export function AdvancedPane() {
  const settings = useSettings().data;
  const paused = useUsage().data?.paused ?? settings?.posting_paused ?? false;
  const save = useSaveSettings();
  const setPaused = useSetPostingPaused();
  const [dataDir, setDataDir] = useState<string | null>(null);
  const [worktree, setWorktree] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);

  if (!settings)
    return (
      <PaneColumn>
        <Loading />
      </PaneColumn>
    );

  const dd = dataDir ?? settings.data_dir;
  const wt = worktree ?? settings.worktree_root;
  const dirty = dd.trim() !== settings.data_dir || wt.trim() !== settings.worktree_root;
  const mcpUrl = `http://127.0.0.1:${settings.mcp_port}/mcp`;

  return (
    <PaneColumn>
      <Pane title="Posting">
        <Kv label="Pause posting everywhere" hint="Reviews still run; nothing is posted to GitLab or GitHub until you resume." htmlFor="adv-paused">
          <Switch
            id="adv-paused"
            checked={paused}
            disabled={setPaused.isPending}
            onCheckedChange={(v) => setPaused.mutate(v, { onSuccess: () => toast.success(v ? "Posting paused everywhere" : "Posting resumed") })}
          />
        </Kv>
        <Kv
          label="MR status after posting"
          hint="Default for every project. A project's Guardrails → Posting or its .warden.yml can set its own."
        >
          <Segmented<MrStatusMode>
            label="Default MR status"
            options={(["off", "labels", "review"] as const).map((m) => ({ value: m, label: MR_STATUS_LABEL[m] }))}
            value={settings.default_mr_status.mode}
            onChange={(mode) =>
              save.mutate(
                { ...settings, default_mr_status: { ...settings.default_mr_status, mode } },
                { onSuccess: () => toast.success(mode === "off" ? "MR status off by default" : `MR status: ${MR_STATUS_LABEL[mode]} for every project`) },
              )
            }
          />
        </Kv>
      </Pane>
      <Pane title="Merge requests">
        <Kv label="Notify me when it's my turn" hint="A notification when an MR needs your review, your approval or your fix. The dock badge counts them." htmlFor="adv-turn">
          <Switch id="adv-turn" checked={settings.notify_your_turn} disabled={save.isPending} onCheckedChange={(v) => save.mutate({ ...settings, notify_your_turn: v })} />
        </Kv>
        <Kv label="Idle after" hint="An open MR with no activity this long shows its age in red on the Board and Timeline." htmlFor="adv-idle">
          <DaysInput id="adv-idle" value={settings.idle_days} onSave={(n) => save.mutate({ ...settings, idle_days: n })} />
        </Kv>
        <Kv label="Stuck after" hint="An MR this long in the same stage is flagged as stuck." htmlFor="adv-stuck">
          <DaysInput id="adv-stuck" value={settings.stuck_days} onSave={(n) => save.mutate({ ...settings, stuck_days: n })} />
        </Kv>
      </Pane>
      <Pane title="Updates">
        <Kv label="Check for updates on start" hint="Asks GitHub for the latest Warden release. Nothing installs without your click." htmlFor="adv-updates">
          <Switch
            id="adv-updates"
            checked={settings.check_updates}
            disabled={save.isPending}
            onCheckedChange={(v) => save.mutate({ ...settings, check_updates: v })}
          />
        </Kv>
        <Kv label="Check now">
          <Button
            size="sm"
            variant="ghost"
            disabled={checking || !api.isTauri()}
            title={api.isTauri() ? undefined : "Only in the desktop app"}
            onClick={() => {
              setChecking(true);
              findUpdate()
                .then((u) => (u ? announceUpdate(u) : toast.success("Warden is up to date")))
                .catch((e) => toast.error(`Update check failed: ${errorMessage(e)}`))
                .finally(() => setChecking(false));
            }}
          >
            {checking ? "Checking…" : "Check for updates"}
          </Button>
        </Kv>
      </Pane>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!dirty || !dd.trim() || !wt.trim()) return;
          save.mutate(
            { ...settings, data_dir: dd.trim(), worktree_root: wt.trim() },
            {
              onSuccess: () => {
                setDataDir(null);
                setWorktree(null);
                toast.success("Folders saved");
              },
            },
          );
        }}
      >
        <Pane
          title="Folders"
          actions={
            <>
              {dirty && (
                <Button size="sm" variant="ghost" onClick={() => { setDataDir(null); setWorktree(null); }}>
                  Revert
                </Button>
              )}
              <Button size="sm" type="submit" variant="default" disabled={!dirty || !dd.trim() || !wt.trim() || save.isPending}>
                Save
              </Button>
            </>
          }
        >
          <Kv label="Data folder" hint="Holds warden.db and logs/" htmlFor="adv-data">
            <Input id="adv-data" className="w-[280px]" value={dd} onChange={(e) => setDataDir(e.target.value)} />
          </Kv>
          <Kv label="Worktree root" hint="Each review checks out the MR here" htmlFor="adv-wt">
            <Input id="adv-wt" className="w-[280px]" value={wt} onChange={(e) => setWorktree(e.target.value)} />
          </Kv>
        </Pane>
      </form>
      <Pane title="MCP server">
        <Kv label="Endpoint" hint="Add it to Claude chat to ask about reviews. Port is set in Claude.">
          <span className="font-mono text-xs">{mcpUrl}</span>
          <CopyButton text={mcpUrl} />
        </Kv>
      </Pane>
      <PaneNote>~ is expanded to your home folder.</PaneNote>
    </PaneColumn>
  );
}

/** Whole days, 1–90; saved on blur or Enter when changed. */
function DaysInput({ id, value, onSave }: { id: string; value: number; onSave: (n: number) => void }) {
  const [text, setText] = useState<string | null>(null);
  const commit = () => {
    if (text == null) return;
    const n = Math.round(Number(text));
    setText(null);
    if (Number.isFinite(n) && n >= 1 && n <= 90 && n !== value) onSave(n);
    else if (text.trim() !== String(value)) toast.error("Enter a number of days from 1 to 90");
  };
  return (
    <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
      <Input
        id={id}
        type="number"
        min={1}
        max={90}
        className="h-7 w-16"
        value={text ?? String(value)}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => e.key === "Enter" && commit()}
      />
      days
    </span>
  );
}
