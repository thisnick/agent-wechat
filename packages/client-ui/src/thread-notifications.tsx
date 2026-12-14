import { useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { Switch } from "./primitives/switch.tsx";
import { PinFeedback } from "./thread-pinning.tsx";
import { Icon } from "./ui.tsx";
export function ThreadNotifications({ connection, account, threadId }: { connection: Connection; account: string; threadId: string }) {
  const model = connection.threadMuting(account, threadId);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  if (!state.supported) return null;
  const known = state.muted !== null;
  return (
    <div className="detail-section">
      <div className="pin-detail-setting">
        <Switch
          className="group-toggle"
          checked={state.muted === true}
          unknown={!known}
          label={known ? t("threadNotifications.muteNotifications") : t("threadNotifications.notificationStateUnavailable")}
          aria-busy={state.busy}
          disabled={state.disabled}
          loading={state.saving}
          onToggle={() => void model.toggle()}
        >
          <span>{t("threadNotifications.muteNotifications")}</span>
        </Switch>
        {!known && (
          <button
            className="icon-btn"
            aria-label={t("threadNotifications.refreshNotificationState")}
            title={t("threadNotifications.refreshNotificationState")}
            disabled={state.busy}
            onClick={() => void model.check()}
          >
            <Icon name="refresh" />
          </button>
        )}
      </div>
      <PinFeedback model={model} kind="notification" />
    </div>
  );
}
