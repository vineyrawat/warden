/**
 * In-app updates from GitHub releases (Tauri updater plugin). The app downloads `latest.json` from
 * the latest release, checks the signature against the public key in tauri.conf.json, installs the
 * new bundle and relaunches. Outside Tauri (browser mock) there is never an update.
 */
import { useEffect, useRef } from "react";
import { toast } from "sonner";

import * as api from "@/lib/api";
import { errorMessage, useSettings } from "@/lib/queries";

export type FoundUpdate = { version: string; notes: string | null; install: () => Promise<void> };

/** `null` when Warden is up to date (or not running in Tauri). */
export async function findUpdate(): Promise<FoundUpdate | null> {
  if (!api.isTauri()) return null;
  const { check } = await import("@tauri-apps/plugin-updater");
  const update = await check();
  if (!update) return null;
  return {
    version: update.version,
    notes: update.body ?? null,
    install: async () => {
      await update.downloadAndInstall();
      const { relaunch } = await import("@tauri-apps/plugin-process");
      await relaunch();
    },
  };
}

/** Shows a sticky toast with "Install and restart" for a found update. */
export function announceUpdate(u: FoundUpdate) {
  toast.info(`Warden ${u.version} is available`, {
    id: "warden-update",
    duration: Infinity,
    description: "Installs in the background, then Warden restarts.",
    action: {
      label: "Install and restart",
      onClick: () => {
        const t = toast.loading(`Installing Warden ${u.version}…`, { id: "warden-update-install" });
        u.install().catch((e) => toast.error(`Update failed: ${errorMessage(e)}`, { id: t }));
      },
    },
  });
}

/** Checks once per launch (when "Check for updates" is on). Errors are logged, never shown. */
export function useUpdateCheck() {
  const enabled = useSettings().data?.check_updates;
  const done = useRef(false);
  useEffect(() => {
    if (!enabled || done.current || !api.isTauri()) return;
    done.current = true;
    findUpdate()
      .then((u) => u && announceUpdate(u))
      .catch((e) => console.warn("warden: update check failed", e));
  }, [enabled]);
}
