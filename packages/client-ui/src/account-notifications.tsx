import { useEffect, useId, useRef, useState } from "react";
import type { Connection } from "./connection.ts";
import { desktop, desktopInvoke } from "./desktop.ts";
import { t } from "./i18n.ts";
import { Switch } from "./primitives/switch.tsx";

type Preference = { enabled: boolean; desktopEnabled: boolean };

export function AccountNotifications({ connection, account, onOpenGeneral }: { connection: Connection; account: string; onOpenGeneral?: () => void }) {
  const id = useId();
  const [saved, setSaved] = useState<Preference>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const lifetime = useRef<AbortController>(new AbortController());
  const request = useRef(0);
  const scope = { connectionId: connection.desktopId, serverId: connection.cache.namespace[1], accountId: account };
  useEffect(() => {
    const current = new AbortController();
    lifetime.current = current;
    setSaved(undefined);
    setBusy(false);
    setError("");
    const refresh = () => {
      const version = ++request.current;
      if (desktop && scope.connectionId)
        void desktopInvoke<Preference>("notifications_account_settings", scope)
          .then((value) => {
            if (!current.signal.aborted && version === request.current) setSaved(value);
          })
          .catch(() => {
            if (!current.signal.aborted && version === request.current) setError(t("accountNotifications.couldnTLoadNotificationSettings"));
          });
    };
    refresh();
    window.addEventListener("desktop-notifications-changed", refresh);
    return () => {
      current.abort();
      window.removeEventListener("desktop-notifications-changed", refresh);
    };
  }, [connection, account]);
  if (!desktop || !connection.desktopId) return null;
  return (
    <div className="account-notifications-row">
      <div className="setting">
        <label htmlFor={id}>
          <strong>{t("accountNotifications.messageNotifications")}</strong>
          <small>{t("accountNotifications.accountDevice")}</small>
        </label>
        <Switch
          id={id}
          checked={saved?.enabled ?? false}
          disabled={!saved || busy}
          onChange={(enabled) => {
            const current = lifetime.current;
            const version = ++request.current;
            setBusy(true);
            setError("");
            void desktopInvoke<Preference>("notifications_account_settings", { ...scope, enabled })
              .then((value) => {
                if (!current.signal.aborted && version === request.current) setSaved(value);
              })
              .catch(() => {
                if (!current.signal.aborted && version === request.current) setError(t("accountNotifications.couldnTSaveTryAgain"));
              })
              .finally(() => {
                if (!current.signal.aborted) setBusy(false);
              });
          }}
        />
      </div>
      {saved && !saved.desktopEnabled && (
        <div className="settings-inline-warning">
          <small>{t("accountNotifications.desktopNotificationsTurnedOff")}</small>
          {onOpenGeneral && (
            <button type="button" className="settings-link-btn" onClick={onOpenGeneral}>
              {t("settings.turnOnInGeneral")}
            </button>
          )}
        </div>
      )}
      {error && <small role="alert">{error}</small>}
    </div>
  );
}
