import { useId, useState, type FormEvent } from "react";
import { connect, type Connection } from "./connection.ts";
import { desktop } from "./desktop.ts";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";
import type { DesktopSettingsStore } from "./settings-desktop-store.ts";
import { ErrorNotice } from "./ui.tsx";

/** Inline form for connecting to a remote hub (Desktop) or switching hub endpoint (Web). */
export function ConnectHubForm({
  desktopStore,
  onConnect,
  onCancel,
}: {
  desktopStore: DesktopSettingsStore;
  onConnect: (connection: Connection) => void;
  onCancel: () => void;
}) {
  const [name, setName] = useState("");
  const [endpoint, setEndpoint] = useState("");
  const [accessKey, setAccessKey] = useState("");
  const [certificate, setCertificate] = useState("");
  const [showAccessKey, setShowAccessKey] = useState(false);
  const [webBusy, setWebBusy] = useState(false);
  const [formError, setFormError] = useState("");

  const nameId = useId();
  const endpointId = useId();
  const keyId = useId();
  const certId = useId();

  const https = endpoint.trim().toLowerCase().startsWith("https://");
  const busy = desktop ? desktopStore.busy : webBusy;

  async function submitConnect(event: FormEvent) {
    event.preventDefault();
    setFormError("");
    if (desktop) {
      const result = await desktopStore.connectRemoteHub({
        name: name.trim(),
        endpoint: endpoint.trim(),
        key: accessKey.trim(),
        certificate: https ? certificate.trim() || null : null,
      });
      if (result.ok) {
        onCancel();
      } else if (result.error) {
        setFormError(result.error);
      }
      return;
    }
    setWebBusy(true);
    try {
      const next = await connect(endpoint, accessKey);
      onConnect(next);
      onCancel();
    } catch (err) {
      setFormError(readableError(err));
    } finally {
      setWebBusy(false);
    }
  }

  return (
    <form className="settings-connect-form" onSubmit={(event) => void submitConnect(event)}>
      <h4>{desktop ? t("settings.connectHubFormTitle") : t("main.connectAgentWechatHub")}</h4>
      {desktop && (
        <label htmlFor={nameId}>
          <span>{t("desktopUi.connectionName")}</span>
          <input id={nameId} value={name} onChange={(event) => setName(event.target.value)} autoComplete="off" required disabled={busy} />
        </label>
      )}
      <label htmlFor={endpointId}>
        <span>{desktop ? t("desktopUi.hubAddress") : t("main.agentWechatHubAddress")}</span>
        <input
          id={endpointId}
          type="url"
          value={endpoint}
          onChange={(event) => setEndpoint(event.target.value)}
          placeholder="https://192.168.1.20:6175"
          required
          disabled={busy}
        />
      </label>
      <div className="settings-field">
        <label htmlFor={keyId}>{desktop ? t("desktopUi.accessKey") : t("main.agentWechatHubAccessKey")}</label>
        <div className="settings-password-field">
          <input
            id={keyId}
            type={showAccessKey ? "text" : "password"}
            value={accessKey}
            onChange={(event) => setAccessKey(event.target.value)}
            autoComplete="off"
            spellCheck={false}
            required
            disabled={busy}
          />
          {!desktop && (
            <button type="button" className="text-button" onClick={() => setShowAccessKey((show) => !show)}>
              {showAccessKey ? t("main.hide") : t("main.show")}
            </button>
          )}
        </div>
      </div>
      {desktop && https && (
        <details className="desktop-certificate">
          <summary>{t("desktopUi.advanced")}</summary>
          <p>{t("desktopUi.mostHubsNeedNoExtra")}</p>
          <label htmlFor={certId}>
            <span>{t("desktopUi.privateCertificateOptional")}</span>
            <textarea
              id={certId}
              value={certificate}
              onChange={(event) => setCertificate(event.target.value)}
              placeholder="-----BEGIN CERTIFICATE-----"
              spellCheck={false}
              disabled={busy}
            />
          </label>
        </details>
      )}
      {formError && <ErrorNotice>{formError}</ErrorNotice>}
      <div className="settings-form-actions">
        <button type="button" className="secondary" disabled={busy} onClick={onCancel}>
          {t("accountSettings.cancel")}
        </button>
        <button type="submit" className="primary" disabled={busy}>
          {busy ? t("desktopUi.connecting") : t("desktopUi.connect")}
        </button>
      </div>
    </form>
  );
}
