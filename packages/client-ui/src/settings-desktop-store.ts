import { useCallback, useEffect, useState } from "react";
import type { Connection } from "./connection.ts";
import {
  desktop,
  desktopConnect,
  desktopHubStatus,
  desktopInvoke,
  resolveLocalHubStatus,
  type DesktopSession,
  type DesktopSettings,
  type LocalHubStatus,
} from "./desktop.ts";
import { t } from "./i18n.ts";

export function desktopErrorMessage(error: unknown): string {
  return typeof error === "string" ? error : error instanceof Error ? error.message : t("desktopUi.operationCouldNotCompleted");
}

export function localHubNoticeTitle(state: LocalHubStatus["state"]): string {
  switch (state) {
    case "crashed":
      return t("desktopUi.localHubCrashed");
    case "failed":
      return t("desktopUi.localHubNotRunning");
    case "stopped":
      return t("desktopUi.localHubStoppedByUser");
    case "official_conflict":
      return t("desktopUi.localHubOfficialConflict");
    case "starting":
      return t("desktopUi.localHubStarting");
    default:
      return t("desktopUi.localHubNotRunning");
  }
}

export function localHubSummary(status: LocalHubStatus, port: number): string {
  switch (status.state) {
    case "running":
      return t("desktopUi.localHubRunningOnPort", { port });
    case "starting":
      return t("desktopUi.localHubStarting");
    case "crashed":
      return t("desktopUi.localHubCrashed");
    case "failed":
      return t("desktopUi.localHubFailed");
    case "official_conflict":
      return t("desktopUi.localHubOfficialConflict");
    default:
      return t("desktopUi.localHubStopped");
  }
}

export function translateNotificationStatus(status?: string): string {
  switch (status) {
    case "Listening for new messages":
      return t("desktopUi.listeningNewMessages");
    case "Waiting for the hub":
      return t("desktopUi.waitingHub");
    case "Connect to a hub to receive notifications":
      return t("desktopUi.connectHubReceiveNotifications");
    case "Notifications off":
      return t("desktopUi.notificationsOff");
    default:
      return status || t("desktopUi.newMessagesUnmutedChats");
  }
}

type RunAction = (operation: () => Promise<void>) => Promise<boolean>;

function useDesktopLocalHubActions({
  localPort,
  networkPort,
  network,
  refresh,
  runAction,
  setNotice,
  setError,
  onConnection,
}: {
  localPort: number;
  networkPort: number;
  network: boolean;
  refresh: () => Promise<DesktopSettings>;
  runAction: RunAction;
  setNotice: (value: string) => void;
  setError: (value: string) => void;
  onConnection?: (connection: Connection) => void;
}) {
  const [hubAction, setHubAction] = useState<"start" | "restart" | "stop" | null>(null);
  const [cancelling, setCancelling] = useState(false);

  const saveLocal = useCallback(async () => {
    await runAction(async () => {
      const session = await desktopInvoke<DesktopSession | null>("desktop_save_local", {
        settings: { localPort, networkPort, networkEnabled: network },
      });
      await refresh();
      setNotice(t("desktopUi.saved"));
      if (session && onConnection) onConnection(await desktopConnect(session));
    });
  }, [localPort, network, networkPort, onConnection, refresh, runAction, setNotice]);

  const stopLeftover = useCallback(async () => {
    await runAction(async () => {
      const session = await desktopInvoke<DesktopSession | null>("desktop_stop_leftover_hub");
      await refresh();
      setNotice(t("desktopUi.leftoverHubStopped"));
      if (session && onConnection) onConnection(await desktopConnect(session));
    });
  }, [onConnection, refresh, runAction, setNotice]);

  const restartLocal = useCallback(
    async (mode: "start" | "restart" = "restart") => {
      setHubAction(mode);
      try {
        await runAction(async () => {
          const session = await desktopInvoke<DesktopSession | null>("desktop_restart_local");
          await refresh();
          setNotice(t("desktopUi.localHubRestarted"));
          if (session && onConnection) onConnection(await desktopConnect(session));
        });
      } finally {
        setHubAction(null);
      }
    },
    [onConnection, refresh, runAction, setNotice],
  );

  const stopLocal = useCallback(async () => {
    setHubAction("stop");
    try {
      await runAction(async () => {
        await desktopInvoke("desktop_stop_local");
        await refresh();
        setNotice(t("desktopUi.localHubStoppedNotice"));
      });
    } finally {
      setHubAction(null);
    }
  }, [refresh, runAction, setNotice]);

  const cancelStart = useCallback(async () => {
    setCancelling(true);
    setError("");
    setNotice("");
    try {
      await desktopInvoke("desktop_cancel_local_start");
      await refresh();
    } catch (err) {
      setError(desktopErrorMessage(err));
    } finally {
      setCancelling(false);
    }
  }, [refresh, setError, setNotice]);

  const toggleKeepLocalRunning = useCallback(
    (next: boolean) => {
      void runAction(async () => {
        try {
          await desktopInvoke("desktop_keep_local_hub", { enabled: next });
        } finally {
          await refresh();
        }
      });
    },
    [refresh, runAction],
  );

  return {
    hubAction,
    cancelling,
    saveLocal,
    stopLeftover,
    restartLocal,
    stopLocal,
    cancelStart,
    toggleKeepLocalRunning,
  };
}

function useDesktopCredentialActions({
  credentialId,
  runAction,
  setNotice,
}: {
  credentialId?: string | null;
  runAction: RunAction;
  setNotice: (value: string) => void;
}) {
  const [revealedState, setRevealedState] = useState<{ id: string; value: string } | null>(null);

  const revealedKeyFor = useCallback(
    (id?: string | null) => {
      const targetId = id ?? credentialId;
      if (!targetId || !revealedState || revealedState.id !== targetId) return null;
      return revealedState.value;
    },
    [credentialId, revealedState],
  );

  const toggleRevealKey = useCallback(
    (id?: string | null) => {
      const targetId = id ?? credentialId;
      if (!targetId) return;
      if (revealedState?.id === targetId) {
        setRevealedState(null);
        return;
      }
      void runAction(async () => {
        const value = await desktopInvoke<string>("desktop_reveal", { id: targetId });
        setRevealedState({ id: targetId, value });
      });
    },
    [credentialId, revealedState, runAction],
  );

  const copyKey = useCallback(
    (id?: string | null) => {
      const targetId = id ?? credentialId;
      if (!targetId) return;
      void runAction(async () => {
        await desktopInvoke("desktop_copy_key", { id: targetId });
        setNotice(t("desktopUi.copied"));
      });
    },
    [credentialId, runAction, setNotice],
  );

  const exportKey = useCallback(
    (id?: string | null) => {
      const targetId = id ?? credentialId;
      if (!targetId) return;
      void runAction(async () => {
        if (await desktopInvoke<boolean>("desktop_export_key", { id: targetId })) {
          setNotice(t("desktopUi.exportedProtectedTokenFile"));
        }
      });
    },
    [credentialId, runAction, setNotice],
  );

  return {
    revealed: revealedKeyFor(credentialId),
    revealedKeyFor,
    toggleRevealKey,
    copyKey,
    exportKey,
  };
}

function useDesktopAppActions({
  settingsActive,
  refresh,
  runAction,
  setNotice,
  setAutostart,
  onConnection,
  onDisconnect,
}: {
  settingsActive?: string | null;
  refresh: () => Promise<DesktopSettings>;
  runAction: RunAction;
  setNotice: (value: string) => void;
  setAutostart: (value: boolean) => void;
  onConnection?: (connection: Connection) => void;
  onDisconnect?: () => void;
}) {
  const toggleNotifications = useCallback(
    (next: boolean) => {
      void runAction(async () => {
        await desktopInvoke("notifications_enabled", { enabled: next });
        window.dispatchEvent(new Event("desktop-notifications-changed"));
        await refresh();
      });
    },
    [refresh, runAction],
  );

  const toggleNotificationSound = useCallback(
    (next: boolean) => {
      void runAction(async () => {
        await desktopInvoke("notifications_sound_enabled", { enabled: next });
        await refresh();
      });
    },
    [refresh, runAction],
  );

  const toggleAutostart = useCallback(
    (next: boolean) => {
      void runAction(async () => {
        await desktopInvoke(`plugin:autostart|${next ? "enable" : "disable"}`);
        setAutostart(next);
      });
    },
    [runAction, setAutostart],
  );

  const installCli = useCallback(() => {
    void runAction(async () => {
      setNotice(await desktopInvoke<string>("desktop_install_cli"));
    });
  }, [runAction, setNotice]);

  const forgetHub = useCallback(
    (id: string) => {
      void runAction(async () => {
        await desktopInvoke("desktop_forget", { id });
        const next = await refresh();
        if (id === settingsActive || !next.active) onDisconnect?.();
      });
    },
    [onDisconnect, refresh, runAction, settingsActive],
  );

  const selectHub = useCallback(
    async (id: string) => {
      await runAction(async () => {
        const command = id === "local" ? "desktop_local" : "desktop_select";
        const session = await desktopInvoke<DesktopSession>(command, id === "local" ? undefined : { id });
        const nextConnection = await desktopConnect(session);
        await refresh();
        if (onConnection) onConnection(nextConnection);
      });
    },
    [onConnection, refresh, runAction],
  );

  const connectRemoteHub = useCallback(
    async ({ name, endpoint, key, certificate }: { name: string; endpoint: string; key: string; certificate: string | null }) => {
      let formError = "";
      const ok = await runAction(async () => {
        try {
          const session = await desktopInvoke<DesktopSession>("desktop_remote", {
            name,
            endpoint,
            key,
            certificate,
          });
          const nextConnection = await desktopConnect(session);
          await refresh();
          if (onConnection) onConnection(nextConnection);
        } catch (err) {
          formError = desktopErrorMessage(err);
          throw err;
        }
      });
      return { ok, error: formError };
    },
    [onConnection, refresh, runAction],
  );

  return {
    toggleNotifications,
    toggleNotificationSound,
    toggleAutostart,
    installCli,
    forgetHub,
    selectHub,
    connectRemoteHub,
  };
}

export type DesktopSettingsStore = ReturnType<typeof useDesktopSettingsStore>;

/** Shared state and native Tauri IPC actions for Desktop settings across General and Hubs tabs. */
export function useDesktopSettingsStore({
  enabled = desktop,
  manageLocal = false,
  onConnection,
  onDisconnect,
}: {
  enabled?: boolean;
  manageLocal?: boolean;
  onConnection?: (connection: Connection) => void;
  onDisconnect?: () => void;
}) {
  const [settings, setSettings] = useState<DesktopSettings | null>(null);
  const [liveStatus, setLiveStatus] = useState<LocalHubStatus | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [localPort, setLocalPort] = useState(6174);
  const [networkPort, setNetworkPort] = useState(6175);
  const [network, setNetwork] = useState(false);
  const [showCertificate, setShowCertificate] = useState(false);
  const [autostart, setAutostart] = useState(false);

  const refresh = useCallback(async () => {
    const value = await desktopInvoke<DesktopSettings>("desktop_settings");
    setSettings(value);
    setLiveStatus(resolveLocalHubStatus(value));
    setLocalPort(value.localPort);
    setNetworkPort(value.networkPort);
    setNetwork(value.networkEnabled);
    return value;
  }, []);

  useEffect(() => {
    if (!enabled) return;
    let active = true;
    void refresh().catch((err) => {
      if (active) setError(desktopErrorMessage(err));
    });
    void desktopInvoke<boolean>("plugin:autostart|is_enabled")
      .then((value) => {
        if (active) setAutostart(value);
      })
      .catch(() => {});
    const stop = desktopHubStatus((status) => {
      if (!active) return;
      setLiveStatus(status);
      setSettings((prev) =>
        prev
          ? {
              ...prev,
              localHubStatus: status,
              localHubError: status.state === "crashed" || status.state === "failed" || status.state === "official_conflict" ? status.reason : null,
              leftoverHub: status.leftover,
            }
          : prev,
      );
    });
    return () => {
      active = false;
      stop();
    };
  }, [enabled, refresh]);

  const runAction: RunAction = useCallback(async (operation) => {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await operation();
      return true;
    } catch (err) {
      setError(desktopErrorMessage(err));
      return false;
    } finally {
      setBusy(false);
    }
  }, []);

  const clearFeedback = useCallback(() => {
    setError("");
    setNotice("");
  }, []);

  const credentialId = manageLocal ? settings?.connections.find((connection) => connection.local)?.id : settings?.active;
  const localActions = useDesktopLocalHubActions({
    localPort,
    networkPort,
    network,
    refresh,
    runAction,
    setNotice,
    setError,
    onConnection,
  });
  const credentialActions = useDesktopCredentialActions({ credentialId, runAction, setNotice });
  const appActions = useDesktopAppActions({
    settingsActive: settings?.active,
    refresh,
    runAction,
    setNotice,
    setAutostart,
    onConnection,
    onDisconnect,
  });

  const hasLocal = Boolean(settings?.connections.some((connection) => connection.local));
  const localStatus = liveStatus ?? resolveLocalHubStatus(settings);
  const showTroubleshootNotice =
    localStatus.state === "crashed" ||
    localStatus.state === "failed" ||
    localStatus.state === "official_conflict" ||
    localStatus.state === "stopped" ||
    localStatus.state === "starting";
  const showReport = localStatus.state === "crashed" || (localStatus.state === "failed" && !localStatus.leftover);
  const localSettings = manageLocal || !settings?.active || settings.active === "local";

  return {
    settings,
    localStatus,
    hasLocal,
    showTroubleshootNotice,
    showReport,
    localSettings,
    credentialId,
    error,
    notice,
    busy,
    localPort,
    setLocalPort,
    networkPort,
    setNetworkPort,
    network,
    setNetwork,
    showCertificate,
    setShowCertificate,
    autostart,
    refresh,
    clearFeedback,
    ...localActions,
    ...credentialActions,
    ...appActions,
  };
}
