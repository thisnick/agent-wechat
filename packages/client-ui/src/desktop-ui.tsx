import { DesktopUpdates } from "./desktop-updates.tsx";
import { useEffect, useRef, useState, type FormEvent } from "react";
import {
  desktopConnect,
  desktopHubStatus,
  desktopInvoke,
  resolveLocalHubStatus,
  type DesktopSession,
  type DesktopSettings,
  type LocalHubStatus,
} from "./desktop.ts";
import type { Connection } from "./connection.ts";
import { richText, t } from "./i18n.ts";
import { useSupportIssueUrl } from "./support-prompt.tsx";
import {
  Icon,
  Notice,
  NoticeAction,
  NoticeDescription,
  NoticeTitle,
  Welcome,
} from "./ui.tsx";
const message = (error: unknown) =>
  typeof error === "string"
    ? error
    : error instanceof Error
    ? error.message
    : t("desktopUi.operationCouldNotCompleted");
function localHubNoticeTitle(state: LocalHubStatus["state"]): string {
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
function localHubSummary(status: LocalHubStatus, port: number): string {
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
    case "stopped":
    case "idle":
    default:
      return t("desktopUi.localHubStopped");
  }
}
/**
 * Says why this device's hub isn't running. When a hub that an earlier run of
 * the app left behind holds the local port, the notice offers to stop it.
 */
function LocalHubNotice({
  title,
  error,
  tone = "error",
  leftover,
  busy,
  onStop,
}: {
  title?: string;
  error: string;
  tone?: "neutral" | "error";
  leftover: boolean;
  busy: boolean;
  onStop: () => void;
}) {
  return (
    <Notice tone={tone}>
      <NoticeTitle>{title ?? t("desktopUi.localHubNotRunning")}</NoticeTitle>
      <NoticeDescription>{error}</NoticeDescription>
      {leftover && (
        <NoticeAction>
          <button type="button" disabled={busy} onClick={onStop}>
            {busy
              ? t("desktopUi.stoppingLeftoverHub")
              : t("desktopUi.stopLeftoverHub")}
          </button>
        </NoticeAction>
      )}
    </Notice>
  );
}
function translateNotificationStatus(status?: string): string {
  switch (status) {
    case "Listening for new messages":
      return t("desktopUi.listeningNewMessages");
    case "Waiting for the hub":
      return t("desktopUi.waitingHub");
    case "Connect to a hub to receive notifications":
    case "Connect to a hub to receive messages":
      return t("desktopUi.connectHubReceiveMessages");
    case "Notifications off":
      return t("desktopUi.notificationsOff");
    default:
      return (
        status || t("desktopUi.newMessagesUnmutedChats")
      );
  }
}
export function DesktopWelcome({
  onConnect,
  error: initialError,
  initialMode = "choose",
}: {
  onConnect: (connection: Connection) => void;
  error: string;
  initialMode?: "choose" | "remote" | "settings";
}) {
  const [settings, setSettings] = useState<DesktopSettings | null>(null);
  const [mode, setMode] = useState<"choose" | "remote" | "settings">(initialMode);
  const [error, setError] = useState(initialError),
    [busy, setBusy] = useState(false);
  const [name, setName] = useState(""),
    [endpoint, setEndpoint] = useState("http://127.0.0.1:6174"),
    [key, setKey] = useState("");
  const [certificate, setCertificate] = useState("");
  const https = endpoint.trim().toLowerCase().startsWith("https://");
  const leftover = mode === "choose" && !!settings?.leftoverHub;
  useEffect(() => {
    if (mode !== "choose") return;
    let cancelled = false;
    void desktopInvoke<DesktopSettings>("desktop_settings")
      .then((value) => {
        if (!cancelled) setSettings(value);
      })
      .catch((error) => {
        if (!cancelled) setError(message(error));
      });
    return () => {
      cancelled = true;
    };
  }, [mode]);
  async function open(command: string, args?: Record<string, unknown>) {
    setBusy(true);
    setError("");
    try {
      const session = await desktopInvoke<DesktopSession>(command, args);
      setKey("");
      onConnect(await desktopConnect(session));
    } catch (error) {
      setError(message(error));
    } finally {
      setBusy(false);
    }
  }
  async function stopLeftover() {
    setBusy(true);
    setError("");
    try {
      const session = await desktopInvoke<DesktopSession | null>(
        "desktop_stop_leftover_hub",
      );
      if (session) onConnect(await desktopConnect(session));
      else setSettings(await desktopInvoke<DesktopSettings>("desktop_settings"));
    } catch (error) {
      setError(message(error));
    } finally {
      setBusy(false);
    }
  }
  async function remote(event: FormEvent) {
    event.preventDefault();
    await open("desktop_remote", {
      name,
      endpoint,
      key,
      certificate: https ? certificate.trim() || null : null,
    });
  }
  if (mode === "settings")
    return (
      <Welcome simulator={false}>
        <button className="step-back" type="button" onClick={() => setMode("choose")}>
          <Icon name="back" /> {t("desktopUi.back")}
        </button>
        <div className="welcome-heading">
          <h1>{t("desktopUi.desktopSettings")}</h1>
        </div>
        <DesktopPreferences
          onConnection={onConnect}
          manageLocal
          focusTroubleshoot={initialMode === "settings"}
        />
      </Welcome>
    );
  return (
    <Welcome simulator={false}>
      <div className="welcome-heading">
        <h1>
          {mode === "remote"
            ? t("desktopUi.connectHub")
            : t("desktopUi.welcomeAgentwechat")}
        </h1>
        <p>
          {mode === "remote"
            ? t("desktopUi.saveConnectionSystemKeyring")
            : t("desktopUi.useDeviceConnectExistingAgent")}
        </p>
      </div>
      {mode === "choose" ? (
        <div className="desktop-choices">
          <button
            className="continue-button"
            disabled={busy}
            onClick={() => void open("desktop_local")}
          >
            {busy ? t("desktopUi.opening") : t("desktopUi.useDevice")}
          </button>
          <button
            className="secondary"
            disabled={busy}
            onClick={() => setMode("remote")}
          >
            {t("desktopUi.connectAnotherHub")}
          </button>
          {settings?.connections
            .filter((connection) => !connection.local)
            .map((connection) => (
              <button
                key={connection.id}
                className="secondary"
                disabled={busy}
                onClick={() =>
                  void open("desktop_select", { id: connection.id })
                }
              >
                {connection.name}
                <small>{connection.endpoint}</small>
              </button>
            ))}
          <button className="text-button" onClick={() => setMode("settings")}>
            {t("desktopUi.desktopSettings")}
          </button>
        </div>
      ) : (
        <form onSubmit={remote} className="desktop-form">
          <label>
            {t("desktopUi.connectionName")}
            <input
              required
              value={name}
              onChange={(event) => setName(event.target.value)}
              autoComplete="off"
            />
          </label>
          <label>
            {t("desktopUi.hubAddress")}
            <input
              required
              type="url"
              value={endpoint}
              onChange={(event) => setEndpoint(event.target.value)}
              autoComplete="off"
            />
          </label>
          <label>
            {t("desktopUi.accessKey")}
            <input
              required
              type="password"
              value={key}
              onChange={(event) => setKey(event.target.value)}
              autoComplete="off"
            />
          </label>
          {https && (
            <details className="desktop-certificate">
              <summary>{t("desktopUi.advanced")}</summary>
              <p>
                {t("desktopUi.mostHubsNeedNoExtra")}
              </p>
              <label>
                {t("desktopUi.privateCertificateOptional")}
                <textarea
                  value={certificate}
                  onChange={(event) => setCertificate(event.target.value)}
                  placeholder="-----BEGIN CERTIFICATE-----"
                  spellCheck={false}
                />
              </label>
            </details>
          )}
          <button className="continue-button" disabled={busy}>
            {busy ? t("desktopUi.connecting") : t("desktopUi.connect")}
          </button>
          <button
            type="button"
            className="secondary"
            disabled={busy}
            onClick={() => {
              setKey("");
              setCertificate("");
              setMode("choose");
            }}
          >
            {t("desktopUi.back")}
          </button>
        </form>
      )}
      {/* The notice below already says why the selected local hub failed. */}
      {error && !(leftover && error === settings?.localHubError) && (
        <p role="alert" className="connection-error">
          {error}
        </p>
      )}
      {leftover && settings?.localHubError && (
        <LocalHubNotice
          error={settings.localHubError}
          leftover
          busy={busy}
          onStop={() => void stopLeftover()}
        />
      )}
    </Welcome>
  );
}
export function DesktopPreferences({
  onConnection,
  onDisconnect,
  manageLocal = false,
  focusTroubleshoot = false,
  issueUrl: suppliedIssueUrl,
}: {
  onConnection?: (connection: Connection) => void;
  onDisconnect?: () => void;
  manageLocal?: boolean;
  focusTroubleshoot?: boolean;
  issueUrl?: string;
}) {
  const [settings, setSettings] = useState<DesktopSettings | null>(null),
    [liveStatus, setLiveStatus] = useState<LocalHubStatus | null>(null),
    [error, setError] = useState("");
  const [busy, setBusy] = useState(false),
    [hubAction, setHubAction] = useState<"start" | "restart" | "stop" | null>(null),
    [cancelling, setCancelling] = useState(false),
    [notice, setNotice] = useState("");
  const [localPort, setLocalPort] = useState(6174),
    [networkPort, setNetworkPort] = useState(6175),
    [network, setNetwork] = useState(false);
  const [revealed, setRevealed] = useState<string | null>(null),
    [showCertificate, setShowCertificate] = useState(false),
    [autostart, setAutostart] = useState(false),
    [webhookUrl, setWebhookUrl] = useState("");
  const troubleshootRef = useRef<HTMLElement | null>(null);
  const fallbackIssueUrl = useSupportIssueUrl(null);
  const issueUrl = suppliedIssueUrl ?? fallbackIssueUrl;
  async function refresh() {
    const value = await desktopInvoke<DesktopSettings>("desktop_settings");
    setSettings(value);
    setLiveStatus(resolveLocalHubStatus(value));
    setLocalPort(value.localPort);
    setNetworkPort(value.networkPort);
    setNetwork(value.networkEnabled);
    setWebhookUrl(value.webhookUrl ?? "");
  }
  useEffect(() => {
    void refresh().catch((error) => setError(message(error)));
    void desktopInvoke<boolean>("plugin:autostart|is_enabled")
      .then(setAutostart)
      .catch(() => {});
    return desktopHubStatus((status) => {
      setLiveStatus(status);
      setSettings((prev) =>
        prev
          ? {
              ...prev,
              localHubStatus: status,
              localHubError:
                status.state === "crashed" ||
                status.state === "failed" ||
                status.state === "official_conflict"
                  ? status.reason
                  : null,
              leftoverHub: status.leftover,
            }
          : prev,
      );
    });
  }, []);
  useEffect(() => {
    if (focusTroubleshoot && troubleshootRef.current) {
      troubleshootRef.current.scrollIntoView({
        behavior: "smooth",
        block: "start",
      });
    }
  }, [focusTroubleshoot, settings !== null]);
  async function action(operation: () => Promise<void>) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await operation();
    } catch (error) {
      setError(message(error));
    } finally {
      setBusy(false);
    }
  }
  async function save(event: FormEvent) {
    event.preventDefault();
    await action(async () => {
      const session = await desktopInvoke<DesktopSession | null>(
        "desktop_save_local",
        { settings: { localPort, networkPort, networkEnabled: network } },
      );
      await refresh();
      setNotice(t("desktopUi.saved"));
      if (session && onConnection) onConnection(await desktopConnect(session));
    });
  }
  async function stopLeftover() {
    await action(async () => {
      const session = await desktopInvoke<DesktopSession | null>(
        "desktop_stop_leftover_hub",
      );
      await refresh();
      setNotice(t("desktopUi.leftoverHubStopped"));
      if (session && onConnection) onConnection(await desktopConnect(session));
    });
  }
  async function restartLocal(mode: "start" | "restart" = "restart") {
    setHubAction(mode);
    try {
      await action(async () => {
        const session = await desktopInvoke<DesktopSession | null>(
          "desktop_restart_local",
        );
        await refresh();
        setNotice(t("desktopUi.localHubRestarted"));
        if (session && onConnection) onConnection(await desktopConnect(session));
      });
    } finally {
      setHubAction(null);
    }
  }
  async function stopLocal() {
    setHubAction("stop");
    try {
      await action(async () => {
        await desktopInvoke("desktop_stop_local");
        await refresh();
        setNotice(t("desktopUi.localHubStoppedNotice"));
      });
    } finally {
      setHubAction(null);
    }
  }
  async function cancelStart() {
    setCancelling(true);
    setError("");
    setNotice("");
    try {
      await desktopInvoke("desktop_cancel_local_start");
      await refresh();
    } catch (error) {
      setError(message(error));
    } finally {
      setCancelling(false);
    }
  }
  const hasLocal = settings?.connections.some((connection) => connection.local);
  const localStatus = liveStatus ?? resolveLocalHubStatus(settings);
  const showTroubleshootNotice =
    localStatus.state === "crashed" ||
    localStatus.state === "failed" ||
    localStatus.state === "official_conflict" ||
    localStatus.state === "stopped" ||
    localStatus.state === "starting";
  const showReport =
    localStatus.state === "crashed" ||
    (localStatus.state === "failed" && !localStatus.leftover);
  const localSettings =
    manageLocal || !settings?.active || settings.active === "local";
  const credentialId = manageLocal
    ? settings?.connections.find((connection) => connection.local)?.id
    : settings?.active;
  return (
    <div className="desktop-preferences">
      <DesktopUpdates />
      <div className="setting">
        <span>
          {t("desktopUi.messageNotifications")}
          <small>
            {translateNotificationStatus(settings?.notificationStatus)}
          </small>
        </span>
        <input
          type="checkbox"
          aria-label={t("desktopUi.messageNotifications")}
          checked={settings?.notificationsEnabled ?? true}
          disabled={busy || !settings}
          onChange={(event) => {
            const enabled = event.target.checked;
            void action(async () => {
              await desktopInvoke("notifications_enabled", { enabled });
              window.dispatchEvent(new Event("desktop-notifications-changed"));
              await refresh();
            });
          }}
        />
      </div>
      <div className="setting">
        <span>{t("desktopUi.notificationSound")}</span>
        <input
          type="checkbox"
          aria-label={t("desktopUi.notificationSound")}
          checked={settings?.notificationSoundEnabled ?? true}
          disabled={busy || !settings}
          onChange={(event) => {
            const enabled = event.target.checked;
            void action(async () => {
              await desktopInvoke("notifications_sound_enabled", { enabled });
              await refresh();
            });
          }}
        />
      </div>
      <form
        className="webhook-setting"
        onSubmit={(event) => {
          event.preventDefault();
          if (busy || !settings) return;
          void action(async () => {
            await desktopInvoke("webhook_settings", {
              enabled: settings.webhookEnabled,
              url: webhookUrl,
            });
            await refresh();
            setNotice(t("desktopUi.saved"));
          });
        }}
      >
        <div className="setting">
          <span>
            {t("desktopUi.messageWebhook")}
            <small>{t("desktopUi.messageWebhookHelp")}</small>
            {settings?.webhookStatus ? (
              <small role="status">{settings.webhookStatus}</small>
            ) : null}
          </span>
          <input
            type="checkbox"
            aria-label={t("desktopUi.messageWebhook")}
            checked={settings?.webhookEnabled ?? false}
            disabled={
              busy ||
              !settings ||
              (!settings.webhookEnabled && !webhookUrl.trim())
            }
            onChange={(event) => {
              const enabled = event.target.checked;
              void action(async () => {
                await desktopInvoke("webhook_settings", {
                  enabled,
                  url: webhookUrl,
                });
                await refresh();
              });
            }}
          />
        </div>
        <label>
          {t("desktopUi.webhookUrl")}
          <input
            type="url"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            placeholder="https://example.com/hooks/wechat"
            value={webhookUrl}
            disabled={busy || !settings}
            onChange={(event) => setWebhookUrl(event.target.value)}
            aria-describedby="desktop-webhook-help"
          />
        </label>
        <div className="webhook-setting-actions">
          <small id="desktop-webhook-help">{t("desktopUi.webhookUrlHelp")}</small>
          <button
            className="secondary"
            disabled={
              busy ||
              !settings ||
              webhookUrl.trim() === (settings.webhookUrl ?? "")
            }
          >
            {t("desktopUi.save")}
          </button>
        </div>
      </form>
      <div className="setting">
        <span>{t("desktopUi.openLogin")}</span>
        <input
          type="checkbox"
          checked={autostart}
          disabled={busy}
          onChange={(event) => {
            const enabled = event.target.checked;
            void action(async () => {
              await desktopInvoke(
                `plugin:autostart|${enabled ? "enable" : "disable"}`,
              );
              setAutostart(enabled);
            });
          }}
        />
      </div>
      {hasLocal && (
        <div className="setting">
          <span>
            {t("desktopUi.keepLocalHubRunning")}
            <small>{t("desktopUi.keepLocalHubRunningHelp")}</small>
          </span>
          <input
            type="checkbox"
            aria-label={t("desktopUi.keepLocalHubRunning")}
            checked={settings?.keepLocalHubRunning ?? false}
            disabled={busy || !settings}
            onChange={(event) => {
              const enabled = event.target.checked;
              void action(async () => {
                try {
                  await desktopInvoke("desktop_keep_local_hub", { enabled });
                } finally {
                  await refresh();
                }
              });
            }}
          />
        </div>
      )}
      {(hasLocal || showTroubleshootNotice) && (
        <section
          id="desktop-troubleshoot"
          ref={troubleshootRef}
          className="desktop-troubleshoot"
          aria-label={t("desktopUi.troubleshoot")}
        >
          <div className="setting">
            <span>
              <strong>{t("desktopUi.troubleshoot")}</strong>
              <small>
                {localHubSummary(localStatus, settings?.localPort ?? localPort)}
              </small>
            </span>
            <div className="troubleshoot-actions">
              {localStatus.state === "starting" ? (
                <button
                  type="button"
                  className="secondary"
                  disabled={cancelling}
                  onClick={() => void cancelStart()}
                >
                  {t("desktopUi.cancelStart")}
                </button>
              ) : localStatus.state === "running" ? (
                <>
                  <button
                    type="button"
                    className="secondary"
                    disabled={busy}
                    onClick={() => void restartLocal("restart")}
                  >
                    {hubAction === "restart"
                      ? t("desktopUi.restartingHub")
                      : t("desktopUi.restartHub")}
                  </button>
                  <button
                    type="button"
                    className="secondary"
                    disabled={busy}
                    onClick={() => void stopLocal()}
                  >
                    {hubAction === "stop"
                      ? t("desktopUi.stoppingHub")
                      : t("desktopUi.stopHub")}
                  </button>
                </>
              ) : !localStatus.leftover && hasLocal ? (
                <button
                  type="button"
                  className="secondary"
                  disabled={busy}
                  onClick={() =>
                    void restartLocal(
                      localStatus.state === "crashed" || localStatus.state === "failed"
                        ? "restart"
                        : "start",
                    )
                  }
                >
                  {hubAction === "start"
                    ? t("desktopUi.startingHub")
                    : hubAction === "restart"
                      ? t("desktopUi.restartingHub")
                      : localStatus.state === "crashed" || localStatus.state === "failed"
                        ? t("desktopUi.restartHub")
                        : t("desktopUi.startHub")}
                </button>
              ) : null}
            </div>
          </div>
          {showTroubleshootNotice && (
            <LocalHubNotice
              title={localHubNoticeTitle(localStatus.state)}
              error={
                localStatus.reason ??
                (localStatus.state === "starting"
                  ? t("desktopUi.localHubStartingHelp")
                  : t("desktopUi.troubleshootHelp"))
              }
              tone={
                localStatus.state === "stopped" || localStatus.state === "starting"
                  ? "neutral"
                  : "error"
              }
              leftover={localStatus.leftover}
              busy={busy}
              onStop={() => void stopLeftover()}
            />
          )}
          {showReport && (
            <div className="troubleshoot-report">
              <p className="desktop-help">
                {richText("desktopUi.reportFeedbackHelp", {
                  command: <code>wx feedback</code>,
                })}
              </p>
              <a
                className="secondary troubleshoot-report-link"
                href={issueUrl}
                target="_blank"
                rel="noopener noreferrer"
              >
                {t("desktopUi.reportIssue")}
              </a>
            </div>
          )}
        </section>
      )}
      {localSettings && (
        <form className="desktop-form" onSubmit={save}>
          <div className="setting">
            <span>
              {t("desktopUi.allowNetworkConnections")}
              <small>
                {t("desktopUi.httpsAccessOtherDevicesUsing")}
              </small>
            </span>
            <input
              type="checkbox"
              checked={network}
              disabled={busy}
              onChange={(event) => setNetwork(event.target.checked)}
            />
          </div>
          <details>
            <summary>{t("desktopUi.connectionPorts")}</summary>
            <div className="desktop-port-fields">
              <label>
                {t("desktopUi.local")}
                <input
                  type="number"
                  min={1024}
                  max={65535}
                  required
                  value={localPort}
                  onChange={(event) => setLocalPort(Number(event.target.value))}
                />
              </label>
              <label>
                {t("desktopUi.network")}
                <input
                  type="number"
                  min={1024}
                  max={65535}
                  required
                  value={networkPort}
                  onChange={(event) =>
                    setNetworkPort(Number(event.target.value))
                  }
                />
              </label>
            </div>
          </details>
          <button className="secondary" disabled={busy}>
            {busy ? t("desktopUi.applying") : t("desktopUi.apply")}
          </button>
        </form>
      )}
      {localSettings && settings?.networkEnabled && (
        <div className="desktop-connection-details">
          {settings.networkAddresses.map((address) => (
            <code key={address}>{address}</code>
          ))}
          <button
            className="text-button"
            onClick={() => setShowCertificate(!showCertificate)}
          >
            {showCertificate
              ? t("desktopUi.hideCertificate")
              : t("desktopUi.showCertificate")}
          </button>
          {showCertificate && (
            <textarea
              readOnly
              value={settings.certificate ?? ""}
              aria-label={t("desktopUi.hubCertificate")}
            />
          )}
        </div>
      )}
      {credentialId && (
        <div className="setting desktop-access-key">
          <span>{t("desktopUi.accessKey")}</span>
          <button
            className="secondary"
            disabled={busy}
            onClick={() => {
              if (revealed) setRevealed(null);
              else
                void action(async () =>
                  setRevealed(
                    await desktopInvoke<string>("desktop_reveal", {
                      id: credentialId,
                    }),
                  ),
                );
            }}
          >
            {revealed ? t("desktopUi.hide") : t("desktopUi.show")}
          </button>
          {revealed && (
            <>
              <input
                readOnly
                value={revealed}
                aria-label={t("desktopUi.accessKey")}
                autoComplete="off"
              />
              <button
                className="secondary"
                onClick={() =>
                  void action(async () => {
                    await desktopInvoke("desktop_copy_key", {
                      id: credentialId,
                    });
                    setNotice(t("desktopUi.copied"));
                  })
                }
              >
                {t("desktopUi.copy")}
              </button>
            </>
          )}
        </div>
      )}
      {credentialId && (
        <button
          className="secondary"
          disabled={busy}
          onClick={() =>
            void action(async () => {
              if (
                await desktopInvoke<boolean>("desktop_export_key", {
                  id: credentialId,
                })
              )
                setNotice(
                  t("desktopUi.exportedProtectedTokenFile"),
                );
            })
          }
        >
          {t("desktopUi.exportKeyCli")}
        </button>
      )}
      <div className="setting">
        <span>
          {t("desktopUi.commandLineTool")}
          <small>{settings?.cliPath}</small>
        </span>
        <button
          className="secondary"
          disabled={busy}
          onClick={() =>
            void action(async () =>
              setNotice(await desktopInvoke<string>("desktop_install_cli")),
            )
          }
        >
          {t("desktopUi.installWx")}
        </button>
      </div>
      <p className="desktop-help">
        {richText("desktopUi.cliConnectionsHelp", {
          command: <code>wx config server add</code>,
        })}
      </p>
      {settings?.connections
        .filter((connection) => !connection.local)
        .map((connection) => (
          <div className="setting" key={connection.id}>
            <span>
              {connection.name}
              <small>{connection.endpoint}</small>
            </span>
            <button
              className="text-button"
              disabled={busy}
              onClick={() =>
                void action(async () => {
                  await desktopInvoke("desktop_forget", { id: connection.id });
                  await refresh();
                  if (connection.id === settings.active) onDisconnect?.();
                })
              }
            >
              {t("desktopUi.forget")}
            </button>
          </div>
        ))}
      {notice && <p role="status">{notice}</p>}
      {error && (
        <p role="alert" className="connection-error">
          {error}
        </p>
      )}
    </div>
  );
}
