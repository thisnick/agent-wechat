import { useEffect, useId, useState } from "react";
import {
  listAvailableCallDevices,
  readSavedCallDevices,
  readSkipVideoPreview,
  subscribeCallPreferences,
  writeSavedCallDevices,
  writeSkipVideoPreview,
} from "./calls/call-preferences.ts";
import { EMPTY_CALL_DEVICES, type CallDeviceSelection, type CallDevicesSnapshot } from "./calls/media-backend.ts";
import type { Connection } from "./connection.ts";
import { desktop } from "./desktop.ts";
import { DesktopUpdates } from "./desktop-updates.tsx";
import { richText, t } from "./i18n.ts";
import { Switch } from "./primitives/switch.tsx";
import { translateNotificationStatus, type DesktopSettingsStore } from "./settings-desktop-store.ts";
import { SupportSettingsLinks } from "./support-prompt.tsx";
import { LanguageSelect } from "./ui.tsx";

export function SettingsGeneralTab({
  connection,
  simulator,
  theme,
  setTheme,
  desktopStore,
  supportIssueUrl,
}: {
  connection: Connection;
  simulator: boolean;
  theme: string;
  setTheme: (theme: string) => void;
  desktopStore: DesktopSettingsStore;
  supportIssueUrl: string;
}) {
  const appearanceId = useId();
  const languageId = useId();
  const cameraPreviewId = useId();
  const micId = useId();
  const speakerId = useId();
  const cameraId = useId();

  const [skipPreview, setSkipPreview] = useState(() => readSkipVideoPreview());
  const [selectedDevices, setSelectedDevices] = useState<CallDeviceSelection>(() => readSavedCallDevices());
  const [devices, setDevices] = useState<CallDevicesSnapshot>(() => ({
    ...EMPTY_CALL_DEVICES,
    supportsOutputSelection: desktop,
  }));

  useEffect(() => {
    let active = true;
    void listAvailableCallDevices().then((snapshot) => {
      if (active) setDevices(snapshot);
    });
    const unsubscribe = subscribeCallPreferences((patch) => {
      if (patch.skipVideoPreview !== undefined) setSkipPreview(patch.skipVideoPreview);
      if (patch.selectedDevices !== undefined) setSelectedDevices(patch.selectedDevices);
    });
    return () => {
      active = false;
      unsubscribe();
    };
  }, []);

  const micValue = devices.audioInputs.some((d) => d.id === selectedDevices.inputDeviceId) ? (selectedDevices.inputDeviceId ?? "") : "";
  const speakerValue = devices.audioOutputs.some((d) => d.id === selectedDevices.outputDeviceId) ? (selectedDevices.outputDeviceId ?? "") : "";
  const cameraValue = devices.videoInputs.some((d) => d.id === selectedDevices.cameraDeviceId) ? (selectedDevices.cameraDeviceId ?? "") : "";

  const hubSummary = simulator
    ? t("settings.hubSimulatorSummary")
    : connection.hubVersion?.version
      ? connection.hubVersion.target
        ? t("settings.hubVersionWithTarget", { version: connection.hubVersion.version, target: connection.hubVersion.target })
        : t("settings.hubVersionSummary", { version: connection.hubVersion.version })
      : connection.endpoint;

  const { settings, busy } = desktopStore;

  return (
    <div className="settings-pane-stack">
      <div className="settings-pane-head">
        <div>
          <h3>{t("settings.generalTitle")}</h3>
          <p>{t("settings.generalDescription")}</p>
        </div>
      </div>

      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{t("settings.groupDisplay")}</span>
          <span className="settings-group-scope">{t("settings.scopeThisApp")}</span>
        </div>
        <div className="settings-card">
          <div className="setting">
            <label htmlFor={appearanceId}>
              <strong>{t("main.appearance")}</strong>
              <small>{t("settings.appearanceHelp")}</small>
            </label>
            <select id={appearanceId} value={theme} onChange={(e) => setTheme(e.target.value)}>
              <option value="system">{t("main.system")}</option>
              <option value="light">{t("main.light")}</option>
              <option value="dark">{t("main.dark")}</option>
            </select>
          </div>
          <div className="setting">
            <label htmlFor={languageId}>
              <strong>{t("main.language")}</strong>
              <small>{desktop ? t("settings.languageHelpDesktop") : t("settings.languageHelpWeb")}</small>
            </label>
            <LanguageSelect id={languageId} />
          </div>
        </div>
      </div>

      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{t("settings.groupCalls")}</span>
          <span className="settings-group-scope">{t("settings.scopeAudioVideo")}</span>
        </div>
        <div className="settings-card">
          <div className="setting">
            <label htmlFor={cameraPreviewId}>
              <strong>{t("settings.cameraPreviewBeforeCalls")}</strong>
              <small>{t("settings.cameraPreviewHelp")}</small>
            </label>
            <Switch
              id={cameraPreviewId}
              label={t("settings.cameraPreviewBeforeCalls")}
              checked={!skipPreview}
              onChange={(showPreview) => {
                setSkipPreview(!showPreview);
                writeSkipVideoPreview(!showPreview);
              }}
            />
          </div>
          <div className="setting">
            <label htmlFor={micId}>
              <strong>{t("calls.microphone")}</strong>
            </label>
            <select
              id={micId}
              value={micValue}
              onChange={(event) => {
                const next = writeSavedCallDevices({ inputDeviceId: event.target.value || undefined });
                setSelectedDevices(next);
              }}
            >
              <option value="">{t("calls.systemDefault")}</option>
              {devices.audioInputs.map((device) => (
                <option key={device.id} value={device.id}>
                  {device.label}
                </option>
              ))}
            </select>
          </div>
          {devices.supportsOutputSelection && (
            <div className="setting">
              <label htmlFor={speakerId}>
                <strong>{t("calls.speaker")}</strong>
              </label>
              <select
                id={speakerId}
                value={speakerValue}
                onChange={(event) => {
                  const next = writeSavedCallDevices({ outputDeviceId: event.target.value || undefined });
                  setSelectedDevices(next);
                }}
              >
                <option value="">{t("calls.systemDefault")}</option>
                {devices.audioOutputs.map((device) => (
                  <option key={device.id} value={device.id}>
                    {device.label}
                  </option>
                ))}
              </select>
            </div>
          )}
          <div className="setting">
            <label htmlFor={cameraId}>
              <strong>{t("calls.camera")}</strong>
            </label>
            <select
              id={cameraId}
              value={cameraValue}
              onChange={(event) => {
                const next = writeSavedCallDevices({ cameraDeviceId: event.target.value || undefined });
                setSelectedDevices(next);
              }}
            >
              <option value="">{t("calls.systemDefault")}</option>
              {devices.videoInputs.map((device) => (
                <option key={device.id} value={device.id}>
                  {device.label}
                </option>
              ))}
            </select>
          </div>
        </div>
      </div>

      {desktop && (
        <div className="settings-group desktop-preferences">
          <div className="settings-group-header">
            <span className="settings-group-eyebrow">{t("settings.groupDesktop")}</span>
            <span className="settings-group-scope">{t("settings.scopeThisComputer")}</span>
          </div>
          <div className="settings-card">
            <div className="setting">
              <span>
                <strong>{t("desktopUi.openLogin")}</strong>
              </span>
              <Switch label={t("desktopUi.openLogin")} checked={desktopStore.autostart} disabled={busy} onChange={desktopStore.toggleAutostart} />
            </div>
            <div className="setting">
              <span>
                <strong>{t("desktopUi.messageNotifications")}</strong>
                <small>{translateNotificationStatus(settings?.notificationStatus)}</small>
              </span>
              <Switch
                label={t("desktopUi.messageNotifications")}
                checked={settings?.notificationsEnabled ?? true}
                disabled={busy || !settings}
                onChange={desktopStore.toggleNotifications}
              />
            </div>
            <div className="setting">
              <span>
                <strong>{t("desktopUi.notificationSound")}</strong>
              </span>
              <Switch
                label={t("desktopUi.notificationSound")}
                checked={settings?.notificationSoundEnabled ?? true}
                disabled={busy || !settings}
                onChange={desktopStore.toggleNotificationSound}
              />
            </div>
            <div className="setting settings-row-cli">
              <span>
                <strong>{t("desktopUi.commandLineTool")}</strong>
                {settings?.cliPath && <small>{settings.cliPath}</small>}
                <small>
                  {richText("desktopUi.cliConnectionsHelp", {
                    command: <code>wx config server add</code>,
                  })}
                </small>
              </span>
              <button type="button" className="secondary" disabled={busy} onClick={desktopStore.installCli}>
                {t("desktopUi.installWx")}
              </button>
            </div>
          </div>
          {desktopStore.notice && (
            <p className="settings-status-note" role="status">
              {desktopStore.notice}
            </p>
          )}
          {desktopStore.error && (
            <p role="alert" className="connection-error">
              {desktopStore.error}
            </p>
          )}
        </div>
      )}

      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{desktop ? t("settings.groupAboutUpdates") : t("settings.groupAbout")}</span>
          <span className="settings-group-scope">{t("settings.scopeVersionSupport")}</span>
        </div>
        <div className="settings-card">
          {desktop ? (
            <DesktopUpdates />
          ) : (
            <div className="setting">
              <span>
                <strong>{t("settings.webUiVersion")}</strong>
                <small>{hubSummary}</small>
              </span>
            </div>
          )}
          {desktop && (
            <div className="setting">
              <span>
                <strong>agent-wechat hub</strong>
                <small>{hubSummary}</small>
              </span>
            </div>
          )}
          <SupportSettingsLinks issueUrl={supportIssueUrl} showDocs />
        </div>
      </div>
    </div>
  );
}
