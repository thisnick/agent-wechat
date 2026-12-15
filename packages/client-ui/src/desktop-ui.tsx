import { DesktopUpdates } from "./desktop-updates.tsx";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { desktopConnect, desktopInvoke, type DesktopSession, type DesktopSettings } from "./desktop.ts";
import type { Connection } from "./connection.ts";
import { richText, t } from "./i18n.ts";
import { Switch } from "./primitives/switch.tsx";
import { desktopErrorMessage, useDesktopSettingsStore, translateNotificationStatus } from "./settings-desktop-store.ts";
import { LocalHubNotice, LocalHubTroubleshootBlock } from "./settings-local-daemon-card.tsx";
import { DOCS_CONNECT_WX_URL } from "./support-prompt.ts";
import { useSupportIssueUrl } from "./support-prompt.tsx";
import { Icon, Welcome } from "./ui.tsx";

const message = desktopErrorMessage;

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
      const session = await desktopInvoke<DesktopSession | null>("desktop_stop_leftover_hub");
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
        <DesktopPreferences onConnection={onConnect} manageLocal focusTroubleshoot={initialMode === "settings"} />
      </Welcome>
    );
  return (
    <Welcome simulator={false}>
      <div className="welcome-heading">
        <h1>{mode === "remote" ? t("desktopUi.connectHub") : t("desktopUi.welcomeAgentwechat")}</h1>
        <p>{mode === "remote" ? t("desktopUi.saveConnectionSystemKeyring") : t("desktopUi.useDeviceConnectExistingAgent")}</p>
      </div>
      {mode === "choose" ? (
        <div className="desktop-choices">
          <button className="continue-button" disabled={busy} onClick={() => void open("desktop_local")}>
            {busy ? t("desktopUi.opening") : t("desktopUi.useDevice")}
          </button>
          <button className="secondary" disabled={busy} onClick={() => setMode("remote")}>
            {t("desktopUi.connectAnotherHub")}
          </button>
          {settings?.connections
            .filter((connection) => !connection.local)
            .map((connection) => (
              <button key={connection.id} className="secondary" disabled={busy} onClick={() => void open("desktop_select", { id: connection.id })}>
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
            <input required value={name} onChange={(event) => setName(event.target.value)} autoComplete="off" />
          </label>
          <label>
            {t("desktopUi.hubAddress")}
            <input required type="url" value={endpoint} onChange={(event) => setEndpoint(event.target.value)} autoComplete="off" />
          </label>
          <label>
            {t("desktopUi.accessKey")}
            <input required type="password" value={key} onChange={(event) => setKey(event.target.value)} autoComplete="off" />
          </label>
          {https && (
            <details className="desktop-certificate">
              <summary>{t("desktopUi.advanced")}</summary>
              <p>{t("desktopUi.mostHubsNeedNoExtra")}</p>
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
      {leftover && settings?.localHubError && <LocalHubNotice error={settings.localHubError} leftover busy={busy} onStop={() => void stopLeftover()} />}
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
  const store = useDesktopSettingsStore({ enabled: true, manageLocal, onConnection, onDisconnect });
  const troubleshootRef = useRef<HTMLElement | null>(null);
  const fallbackIssueUrl = useSupportIssueUrl(null);
  const issueUrl = suppliedIssueUrl ?? fallbackIssueUrl;
  const { settings, hasLocal, showTroubleshootNotice, localSettings, credentialId, busy } = store;
  const hasSettings = settings !== null;

  useEffect(() => {
    if (focusTroubleshoot && hasSettings && troubleshootRef.current) {
      troubleshootRef.current.scrollIntoView({
        behavior: "smooth",
        block: "start",
      });
    }
  }, [focusTroubleshoot, hasSettings]);

  function save(event: FormEvent) {
    event.preventDefault();
    void store.saveLocal();
  }

  return (
    <div className="desktop-preferences">
      <DesktopUpdates />
      <div className="setting">
        <span>
          {t("desktopUi.messageNotifications")}
          <small>{translateNotificationStatus(settings?.notificationStatus)}</small>
        </span>
        <Switch
          label={t("desktopUi.messageNotifications")}
          checked={settings?.notificationsEnabled ?? true}
          disabled={busy || !settings}
          onChange={store.toggleNotifications}
        />
      </div>
      <div className="setting">
        <span>{t("desktopUi.notificationSound")}</span>
        <Switch
          label={t("desktopUi.notificationSound")}
          checked={settings?.notificationSoundEnabled ?? true}
          disabled={busy || !settings}
          onChange={store.toggleNotificationSound}
        />
      </div>
      <div className="setting">
        <span>{t("desktopUi.openLogin")}</span>
        <Switch label={t("desktopUi.openLogin")} checked={store.autostart} disabled={busy} onChange={store.toggleAutostart} />
      </div>
      {hasLocal && (
        <div className="setting">
          <span>
            {t("desktopUi.keepLocalHubRunning")}
            <small>{t("desktopUi.keepLocalHubRunningHelp")}</small>
          </span>
          <Switch
            label={t("desktopUi.keepLocalHubRunning")}
            checked={settings?.keepLocalHubRunning ?? false}
            disabled={busy || !settings}
            onChange={store.toggleKeepLocalRunning}
          />
        </div>
      )}
      {(hasLocal || showTroubleshootNotice) && (
        <section id="desktop-troubleshoot" ref={troubleshootRef} aria-label={t("desktopUi.troubleshoot")}>
          <LocalHubTroubleshootBlock desktopStore={store} supportIssueUrl={issueUrl} className="desktop-troubleshoot" />
        </section>
      )}
      {localSettings && (
        <form className="desktop-form" onSubmit={save}>
          <div className="setting">
            <span>
              {t("desktopUi.allowNetworkConnections")}
              <small>{t("desktopUi.httpsAccessOtherDevicesUsing")}</small>
            </span>
            <Switch label={t("desktopUi.allowNetworkConnections")} checked={store.network} disabled={busy} onChange={store.setNetwork} />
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
                  value={store.localPort}
                  onChange={(event) => store.setLocalPort(Number(event.target.value))}
                />
              </label>
              <label>
                {t("desktopUi.network")}
                <input
                  type="number"
                  min={1024}
                  max={65535}
                  required
                  value={store.networkPort}
                  onChange={(event) => store.setNetworkPort(Number(event.target.value))}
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
          <button type="button" className="text-button" onClick={() => store.setShowCertificate(!store.showCertificate)}>
            {store.showCertificate ? t("desktopUi.hideCertificate") : t("desktopUi.showCertificate")}
          </button>
          {store.showCertificate && <textarea readOnly value={settings.certificate ?? ""} aria-label={t("desktopUi.hubCertificate")} />}
        </div>
      )}
      {credentialId && (
        <div className="setting desktop-access-key">
          <span>{t("desktopUi.accessKey")}</span>
          <button type="button" className="secondary" disabled={busy} onClick={() => store.toggleRevealKey(credentialId)}>
            {store.revealed ? t("desktopUi.hide") : t("desktopUi.show")}
          </button>
          {store.revealed && (
            <>
              <input readOnly value={store.revealed} aria-label={t("desktopUi.accessKey")} autoComplete="off" />
              <button type="button" className="secondary" onClick={() => store.copyKey(credentialId)}>
                {t("desktopUi.copy")}
              </button>
            </>
          )}
        </div>
      )}
      {credentialId && (
        <button type="button" className="secondary" disabled={busy} onClick={() => store.exportKey(credentialId)}>
          {t("desktopUi.exportKeyCli")}
        </button>
      )}
      <div className="setting">
        <span>
          {t("desktopUi.commandLineTool")}
          <small>{settings?.cliPath}</small>
        </span>
        <button type="button" className="secondary" disabled={busy} onClick={store.installCli}>
          {t("desktopUi.installWx")}
        </button>
      </div>
      <p className="desktop-help">
        {richText("desktopUi.cliConnectionsWelcomeHelp", {
          command: <code>wx config servers add</code>,
        })}{" "}
        <a className="settings-inline-doc-link" href={DOCS_CONNECT_WX_URL} target="_blank" rel="noopener noreferrer">
          {t("desktopUi.setupGuide")}
          <Icon name="external" />
        </a>
      </p>
      {settings?.connections
        .filter((connection) => !connection.local)
        .map((connection) => (
          <div className="setting" key={connection.id}>
            <span>
              {connection.name}
              <small>{connection.endpoint}</small>
            </span>
            <button type="button" className="text-button" disabled={busy} onClick={() => store.forgetHub(connection.id)}>
              {t("desktopUi.forget")}
            </button>
          </div>
        ))}
      {store.notice && <p role="status">{store.notice}</p>}
      {store.error && (
        <p role="alert" className="connection-error">
          {store.error}
        </p>
      )}
    </div>
  );
}
