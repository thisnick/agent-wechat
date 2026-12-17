import { useEffect, useRef, type FormEvent } from "react";
import { richText, t } from "./i18n.ts";
import { Switch } from "./primitives/switch.tsx";
import { localHubNoticeTitle, localHubSummary, type DesktopSettingsStore } from "./settings-desktop-store.ts";
import { Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "./ui.tsx";

/**
 * Says why this device's hub isn't running. When a hub that an earlier run of
 * the app left behind holds the local port, the notice offers to stop it.
 */
export function LocalHubNotice({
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
            {busy ? t("desktopUi.stoppingLeftoverHub") : t("desktopUi.stopLeftoverHub")}
          </button>
        </NoticeAction>
      )}
    </Notice>
  );
}

/** Access key show/copy/export row scoped to one specific desktop hub connection ID. */
export function HubAccessKeyCard({
  credentialId,
  title,
  badge,
  helpText,
  docsUrl,
  docsLabel,
  desktopStore,
}: {
  credentialId: string;
  title: string;
  badge?: string;
  helpText: string;
  docsUrl?: string;
  docsLabel?: string;
  desktopStore: DesktopSettingsStore;
}) {
  const revealed = desktopStore.revealedKeyFor(credentialId);
  return (
    <div className="setting settings-key-row">
      <span>
        <span className="settings-owner-key-title">
          <strong>{title}</strong>
          {badge && <span className="settings-badge settings-badge--warn">{badge}</span>}
        </span>
        <small>
          {helpText}
          {docsUrl && docsLabel && (
            <>
              {" "}
              <a className="settings-inline-doc-link" href={docsUrl} target="_blank" rel="noopener noreferrer">
                {docsLabel}
                <Icon name="external" />
              </a>
            </>
          )}
        </small>
      </span>
      <div className="settings-inline-actions">
        <button type="button" className="secondary" disabled={desktopStore.busy} onClick={() => desktopStore.toggleRevealKey(credentialId)}>
          {revealed ? t("main.hide") : t("main.show")}
        </button>
        <button type="button" className="secondary" disabled={desktopStore.busy} onClick={() => desktopStore.copyKey(credentialId)}>
          {t("desktopUi.copy")}
        </button>
        <button type="button" className="secondary" disabled={desktopStore.busy} onClick={() => desktopStore.exportKey(credentialId)}>
          {t("desktopUi.exportKeyCli")}
        </button>
      </div>
      {revealed && (
        <div className="settings-revealed-key">
          <input readOnly value={revealed} aria-label={t("desktopUi.accessKey")} />
        </div>
      )}
    </div>
  );
}

/** Shared local hub daemon troubleshoot status, controls, and error/report callouts. */
export function LocalHubTroubleshootBlock({
  desktopStore,
  supportIssueUrl,
  className,
}: {
  desktopStore: DesktopSettingsStore;
  supportIssueUrl: string;
  className: string;
}) {
  const { settings, localStatus, hasLocal, showTroubleshootNotice, showReport, busy } = desktopStore;
  const needsTroubleshoot =
    localStatus.state === "crashed" || localStatus.state === "failed" || localStatus.state === "official_conflict" || localStatus.leftover;
  return (
    <div className={className}>
      <div className="setting">
        <span>
          <strong>{needsTroubleshoot ? t("desktopUi.troubleshoot") : t("desktopUi.status")}</strong>
          <small>{localHubSummary(localStatus, settings?.localPort ?? desktopStore.localPort)}</small>
        </span>
        <div className="troubleshoot-actions">
          {localStatus.state === "starting" ? (
            <button type="button" className="secondary" disabled={desktopStore.cancelling} onClick={() => void desktopStore.cancelStart()}>
              {t("desktopUi.cancelStart")}
            </button>
          ) : localStatus.state === "running" ? (
            <>
              <button type="button" className="secondary" disabled={busy} onClick={() => void desktopStore.restartLocal("restart")}>
                {desktopStore.hubAction === "restart" ? t("desktopUi.restartingHub") : t("desktopUi.restartHub")}
              </button>
              <button type="button" className="secondary" disabled={busy} onClick={() => void desktopStore.stopLocal()}>
                {desktopStore.hubAction === "stop" ? t("desktopUi.stoppingHub") : t("desktopUi.stopHub")}
              </button>
            </>
          ) : !localStatus.leftover && hasLocal ? (
            <button
              type="button"
              className="secondary"
              disabled={busy}
              onClick={() => void desktopStore.restartLocal(localStatus.state === "crashed" || localStatus.state === "failed" ? "restart" : "start")}
            >
              {desktopStore.hubAction === "start"
                ? t("desktopUi.startingHub")
                : desktopStore.hubAction === "restart"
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
          error={localStatus.reason ?? (localStatus.state === "starting" ? t("desktopUi.localHubStartingHelp") : t("desktopUi.troubleshootHelp"))}
          tone={localStatus.state === "stopped" || localStatus.state === "starting" ? "neutral" : "error"}
          leftover={localStatus.leftover}
          busy={busy}
          onStop={() => void desktopStore.stopLeftover()}
        />
      )}
      {showReport && (
        <div className="troubleshoot-report">
          <p className="desktop-help">
            {richText("desktopUi.reportFeedbackHelp", {
              command: <code>wx feedback</code>,
            })}
          </p>
          <a className="secondary troubleshoot-report-link" href={supportIssueUrl} target="_blank" rel="noopener noreferrer">
            {t("desktopUi.reportIssue")}
          </a>
        </div>
      )}
    </div>
  );
}

/** Separated local hub daemon section inside the Settings Hubs tab. */
export function LocalHubDaemonSection({
  desktopStore,
  isLocalActive,
  focusTroubleshoot,
  supportIssueUrl,
  onOpenAccessKeys,
}: {
  desktopStore: DesktopSettingsStore;
  isLocalActive: boolean;
  focusTroubleshoot: boolean;
  supportIssueUrl: string;
  onOpenAccessKeys: () => void;
}) {
  const troubleshootRef = useRef<HTMLElement>(null);
  const scrolledRef = useRef(false);
  const { settings, hasLocal, showTroubleshootNotice, busy } = desktopStore;
  const localConnection = settings?.connections.find((item) => item.local);
  const localActiveMatched = isLocalActive && Boolean(localConnection) && settings?.active === localConnection?.id;
  const hasSettings = settings !== null;

  useEffect(() => {
    if (!focusTroubleshoot || !hasSettings || scrolledRef.current || !troubleshootRef.current) return;
    scrolledRef.current = true;
    const reducedMotion = typeof globalThis.matchMedia === "function" && globalThis.matchMedia("(prefers-reduced-motion: reduce)").matches;
    troubleshootRef.current.scrollIntoView({ behavior: reducedMotion ? "auto" : "smooth", block: "start" });
  }, [focusTroubleshoot, hasSettings]);

  if (!hasLocal && !showTroubleshootNotice) return null;

  function saveLocalPorts(event: FormEvent) {
    event.preventDefault();
    void desktopStore.saveLocal();
  }

  return (
    <section id="desktop-troubleshoot" ref={troubleshootRef} className="settings-group" aria-label={t("desktopUi.troubleshoot")}>
      <div className="settings-group-header">
        <span className="settings-group-eyebrow">{t("settings.localDaemonTitle")}</span>
      </div>
      <div className="settings-card">
        <LocalHubTroubleshootBlock desktopStore={desktopStore} supportIssueUrl={supportIssueUrl} className="desktop-troubleshoot settings-local-troubleshoot" />

        {hasLocal && (
          <div className="setting">
            <span>
              <strong>{t("desktopUi.keepLocalHubRunning")}</strong>
              <small>{t("desktopUi.keepLocalHubRunningHelp")}</small>
            </span>
            <Switch
              label={t("desktopUi.keepLocalHubRunning")}
              checked={settings?.keepLocalHubRunning ?? false}
              disabled={busy || !settings}
              onChange={desktopStore.toggleKeepLocalRunning}
            />
          </div>
        )}

        {localActiveMatched && localConnection && (
          <>
            <form className="desktop-form settings-local-ports-form" onSubmit={saveLocalPorts}>
              <div className="setting">
                <span>
                  <strong>{t("desktopUi.allowNetworkConnections")}</strong>
                  <small>{t("desktopUi.httpsAccessOtherDevicesUsing")}</small>
                </span>
                <Switch label={t("desktopUi.allowNetworkConnections")} checked={desktopStore.network} disabled={busy} onChange={desktopStore.setNetwork} />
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
                      value={desktopStore.localPort}
                      onChange={(event) => desktopStore.setLocalPort(Number(event.target.value))}
                    />
                  </label>
                  <label>
                    {t("desktopUi.network")}
                    <input
                      type="number"
                      min={1024}
                      max={65535}
                      required
                      value={desktopStore.networkPort}
                      onChange={(event) => desktopStore.setNetworkPort(Number(event.target.value))}
                    />
                  </label>
                </div>
              </details>
              <div className="settings-local-ports-actions">
                <button type="submit" className="secondary" disabled={busy}>
                  {busy ? t("desktopUi.applying") : t("desktopUi.apply")}
                </button>
              </div>
            </form>

            {settings?.networkEnabled && (
              <div className="desktop-connection-details settings-network-details">
                {settings.networkAddresses.map((address) => (
                  <code key={address}>{address}</code>
                ))}
                <button type="button" className="text-button" onClick={() => desktopStore.setShowCertificate(!desktopStore.showCertificate)}>
                  {desktopStore.showCertificate ? t("desktopUi.hideCertificate") : t("desktopUi.showCertificate")}
                </button>
                {desktopStore.showCertificate && <textarea readOnly value={settings.certificate ?? ""} aria-label={t("desktopUi.hubCertificate")} />}
              </div>
            )}

            <div className="setting">
              <span>
                <strong>{t("settings.tabAccessKeys")}</strong>
                <small>{t("settings.hubsAccessKeysHelp")}</small>
              </span>
              <button type="button" className="secondary" onClick={onOpenAccessKeys}>
                {t("settings.manageAccessKeys")}
              </button>
            </div>
          </>
        )}
      </div>
    </section>
  );
}
