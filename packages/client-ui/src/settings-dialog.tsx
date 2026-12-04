import { t } from "./i18n.ts";
import { SupportSettingsLinks } from "./support-prompt.tsx";
import { desktop, type LocalHubStatus } from "./desktop.ts";
import { DesktopPreferences } from "./desktop-ui.tsx";
import { LocalCacheSettings } from "./local-cache-settings.tsx";
import type { Connection } from "./connection.ts";
import type { Account, HubSession, SessionState } from "./session.ts";
import { Button, LanguageSelect } from "./ui.tsx";
import { AccountSettings } from "./account-settings.tsx";
import { router } from "./router.ts";
import type { ViewRoute } from "./routes.ts";

/** The settings dialog: appearance, language, the hub, this device, accounts and support links. */
export function SettingsDialog({
  connection,
  session,
  state,
  account,
  simulator,
  view,
  theme,
  setTheme,
  switchAccount,
  onConnect,
  disconnect,
  isLocalActive,
  localHubStatus,
  focusTroubleshoot,
  supportIssueUrl,
}: {
  connection: Connection;
  session: HubSession;
  state: SessionState;
  account: Account | undefined;
  simulator: boolean;
  view: ViewRoute;
  theme: string;
  setTheme: (theme: string) => void;
  switchAccount: (replace?: boolean) => void;
  onConnect: (connection: Connection) => void;
  disconnect: (openSettings?: boolean) => void;
  isLocalActive: boolean;
  localHubStatus: LocalHubStatus | null;
  focusTroubleshoot: boolean;
  supportIssueUrl: string;
}) {
  return (
    <div className="overlay-backdrop" onClick={() => router.up(view)}>
      <section
        className="modal settings-modal"
        role="dialog"
        aria-modal="true"
        aria-label={t("main.settings")}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <h2>{t("main.settings")}</h2>
          <Button
            icon="close"
            label={t("main.closeSettings")}
            onClick={() => router.up(view)}
          />
        </div>
        <div className="modal-body">
          <label className="setting">
            {t("main.appearance")}
            <select
              value={theme}
              onChange={(e) => setTheme(e.target.value)}
            >
              <option value="system">{t("main.system")}</option>
              <option value="light">{t("main.light")}</option>
              <option value="dark">{t("main.dark")}</option>
            </select>
          </label>
          <label className="setting">
            {t("main.language")}
            <LanguageSelect />
          </label>
          <div className="setting">
            <span>
              agent-wechat hub<small>{connection.endpoint}</small>
            </span>
            {simulator
              ? t("main.simulator2")
              : isLocalActive && localHubStatus?.state === "starting"
                ? t("desktopUi.localHubStarting")
                : isLocalActive && localHubStatus?.state === "official_conflict"
                  ? t("desktopUi.localHubPaused")
                  : isLocalActive &&
                      (localHubStatus?.state === "stopped" ||
                        localHubStatus?.state === "crashed" ||
                        localHubStatus?.state === "failed")
                    ? t("desktopUi.localHubStopped")
                    : state.connected
                      ? t("main.connected")
                      : state.reconnecting
                        ? t("main.reconnecting")
                        : state.error
                          ? t("main.unreachable")
                          : t("main.connecting")}
          </div>
          {desktop && (
            <>
              <DesktopPreferences
                onConnection={onConnect}
                onDisconnect={() => disconnect(false)}
                focusTroubleshoot={focusTroubleshoot}
                issueUrl={supportIssueUrl}
              />
              <button className="secondary" onClick={() => disconnect(false)}>{t("main.switchHub")}</button>
            </>
          )}
          {state.account && (
            <LocalCacheSettings
              connection={connection}
              account={state.account}
            />
          )}
          <div className="setting settings-accounts">
            <span>{t("main.accounts")}</span>
            <button className="secondary" onClick={() => switchAccount()}>
              {t("main.manage2")}
            </button>
          </div>
          {account && (
            <AccountSettings
              key={account.id}
              connection={connection}
              account={account}
              signedOut={() => {
                session.deactivate(account.id);
                switchAccount(true);
              }}
              removed={() => {
                session.deactivate(account.id);
                void connection.clearCache(account.id);
                switchAccount(true);
              }}
            />
          )}
          <SupportSettingsLinks issueUrl={supportIssueUrl} />
        </div>
      </section>
    </div>
  );
}
