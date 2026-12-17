import { useEffect, useState } from "react";
import { bootstrap, previewHubs, type Connection, type PreviewHub } from "./connection.ts";
import { desktop, type LocalHubStatus } from "./desktop.ts";
import { t } from "./i18n.ts";
import { readableError, type SessionState } from "./session.ts";
import { ConnectHubForm } from "./settings-connect-hub-form.tsx";
import type { DesktopSettingsStore } from "./settings-desktop-store.ts";
import { LocalHubDaemonSection } from "./settings-local-daemon-card.tsx";
import { ErrorNotice, Icon, IconButton } from "./ui.tsx";

function hubStatusLabel({
  simulator,
  state,
  isLocalActive,
  localStatus,
}: {
  simulator: boolean;
  state: SessionState;
  isLocalActive: boolean;
  localStatus: LocalHubStatus;
}): string {
  if (simulator) return t("main.simulator2");
  if (isLocalActive && localStatus.state === "crashed") return t("desktopUi.localHubCrashed");
  if (isLocalActive && localStatus.state === "failed") return t("desktopUi.localHubFailed");
  if (isLocalActive && localStatus.state === "official_conflict") return t("desktopUi.localHubPaused");
  if (isLocalActive && localStatus.state === "stopped") return t("desktopUi.localHubStopped");
  if (isLocalActive && localStatus.state === "starting") return t("desktopUi.localHubStarting");
  if (state.connected) return t("main.connected");
  if (state.reconnecting) return t("main.reconnecting");
  if (state.error) return t("main.unreachable");
  return t("main.connecting");
}

/** Hubs settings tab: hub switching, inline remote-hub connect form, and separated local daemon controls. */
export function SettingsHubsTab({
  connection,
  state,
  simulator,
  isLocalActive,
  localHubStatus,
  focusTroubleshoot,
  desktopStore,
  onConnect,
  onDisconnect,
  onOpenAccessKeys,
  supportIssueUrl,
}: {
  connection: Connection;
  state: SessionState;
  simulator: boolean;
  isLocalActive: boolean;
  localHubStatus: LocalHubStatus | null;
  focusTroubleshoot: boolean;
  desktopStore: DesktopSettingsStore;
  onConnect: (connection: Connection) => void;
  onDisconnect: () => void;
  onOpenAccessKeys: () => void;
  supportIssueUrl: string;
}) {
  const [showAddForm, setShowAddForm] = useState(false);
  const [webBusy, setWebBusy] = useState(false);
  const [webError, setWebError] = useState("");
  const [devHubs, setDevHubs] = useState<PreviewHub[]>([]);

  const { settings, busy } = desktopStore;
  const localStatus = localHubStatus ?? desktopStore.localStatus;
  const activeConnection = settings?.connections.find((item) => item.id === settings.active);
  const statusLabel = hubStatusLabel({ simulator, state, isLocalActive, localStatus });

  useEffect(() => {
    if (desktop) return;
    let cancelled = false;
    void previewHubs()
      .then((list) => {
        if (!cancelled) setDevHubs(list);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <div className="settings-pane-stack">
      <div className="settings-pane-head">
        <div>
          <h3>{t("settings.hubsTitle")}</h3>
        </div>
        <button
          type="button"
          className="secondary settings-head-btn"
          disabled={desktop ? busy : webBusy}
          onClick={() => {
            setShowAddForm((open) => !open);
            setWebError("");
            desktopStore.clearFeedback();
          }}
        >
          <Icon name={showAddForm ? "close" : "plus"} />
          <span>{showAddForm ? t("settings.closeConnectForm") : t("settings.connectHub")}</span>
        </button>
      </div>

      {showAddForm && (
        <ConnectHubForm
          desktopStore={desktopStore}
          onConnect={onConnect}
          onCancel={() => {
            setShowAddForm(false);
            setWebError("");
            desktopStore.clearFeedback();
          }}
        />
      )}

      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{desktop ? t("settings.groupSavedHubs") : t("settings.groupCurrentConnection")}</span>
        </div>

        {desktop ? (
          <div className="settings-selectable-list">
            {(settings?.connections ?? []).map((item) => {
              const isActive = item.id === settings?.active;
              const badgeText = isActive
                ? statusLabel
                : item.local
                  ? t("settings.localHubBadge", {
                      status: localStatus.state === "running" ? t("settings.runningInBackground") : t("desktopUi.localHubStopped"),
                    })
                  : null;
              const okBadge = isActive && state.connected && (!item.local || localStatus.state === "running");
              return (
                <div key={item.id} className={`settings-selectable-item${isActive ? " is-selected" : ""}`}>
                  <div className="settings-selectable-static">
                    <span className="settings-hub-icon" aria-hidden="true">
                      <Icon name="server" />
                    </span>
                    <span className="settings-selectable-meta">
                      <span className="settings-selectable-title">
                        <strong>{item.name}</strong>
                        {badgeText && <span className={`settings-badge${okBadge ? " settings-badge--ok" : ""}`}>{badgeText}</span>}
                      </span>
                      <span className="settings-selectable-sub">{item.endpoint}</span>
                    </span>
                  </div>
                  <div className="settings-selectable-actions settings-hub-actions">
                    {!isActive ? (
                      <button type="button" className="secondary settings-hub-connect-btn" disabled={busy} onClick={() => void desktopStore.selectHub(item.id)}>
                        {t("desktopUi.connect")}
                      </button>
                    ) : (
                      <span aria-hidden="true" />
                    )}
                    {!item.local ? (
                      <IconButton
                        icon="trash"
                        label={t("desktopUi.forgetHub", { name: item.name })}
                        title={t("desktopUi.forget")}
                        className="settings-hub-forget-btn"
                        disabled={busy}
                        onClick={() => desktopStore.forgetHub(item.id)}
                      />
                    ) : (
                      <span className="settings-hub-action-spacer" aria-hidden="true" />
                    )}
                  </div>
                </div>
              );
            })}
            <div className="settings-hub-footer-actions">
              <button type="button" className="secondary" disabled={busy} onClick={onDisconnect}>
                {t("main.switchHub")}
              </button>
            </div>
          </div>
        ) : (
          <div className="settings-card">
            <div className="setting">
              <span>
                <strong>{simulator ? t("main.simulator2") : "agent-wechat hub"}</strong>
                <small className="settings-hub-endpoint">{connection.endpoint}</small>
              </span>
              <div className="settings-inline-actions">
                <span className={`settings-badge${state.connected && !simulator ? " settings-badge--ok" : ""}`}>{statusLabel}</span>
                <button type="button" className="secondary" disabled={webBusy} onClick={onDisconnect}>
                  {t("main.switchHub")}
                </button>
              </div>
            </div>
            {devHubs.length > 1 && (
              <div className="setting settings-preview-hubs-row">
                <span>
                  <strong>{t("main.previewHubs")}</strong>
                </span>
                <div className="settings-inline-actions">
                  {devHubs.map((hub) => (
                    <button
                      key={hub.id}
                      type="button"
                      className="secondary"
                      disabled={webBusy || hub.endpoint === connection.endpoint}
                      onClick={() => {
                        setWebBusy(true);
                        setWebError("");
                        void bootstrap(undefined, hub.id)
                          .then((next) => {
                            if (!next) throw Error(t("main.reopenPrivatePreviewLinkChoose"));
                            onConnect(next);
                          })
                          .catch((err) => setWebError(readableError(err)))
                          .finally(() => setWebBusy(false));
                      }}
                    >
                      {hub.name}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>
        )}
        {!desktop && webError && <ErrorNotice>{webError}</ErrorNotice>}
      </div>

      {desktop && activeConnection && !activeConnection.local && (
        <div className="settings-group">
          <div className="settings-group-header">
            <span className="settings-group-eyebrow">{t("settings.remoteCredentialsTitle", { hub: activeConnection.name })}</span>
          </div>
          <div className="settings-card">
            <div className="setting">
              <span>
                <strong>{t("settings.tabAccessKeys")}</strong>
                <small>{t("settings.hubsAccessKeysHelp")}</small>
              </span>
              <button type="button" className="secondary" onClick={onOpenAccessKeys}>
                {t("settings.manageAccessKeys")}
              </button>
            </div>
          </div>
        </div>
      )}

      {desktop && (
        <LocalHubDaemonSection
          desktopStore={desktopStore}
          isLocalActive={isLocalActive}
          focusTroubleshoot={focusTroubleshoot}
          supportIssueUrl={supportIssueUrl}
          onOpenAccessKeys={onOpenAccessKeys}
        />
      )}

      {desktop && desktopStore.notice && (
        <p className="settings-status-note" role="status">
          {desktopStore.notice}
        </p>
      )}
      {desktop && !showAddForm && desktopStore.error && (
        <p role="alert" className="connection-error">
          {desktopStore.error}
        </p>
      )}
    </div>
  );
}
