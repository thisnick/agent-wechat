import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import type { Account, SessionState } from "./session.ts";
import type { SettingsSection } from "./settings-dialog.tsx";
import { ErrorNotice, Icon } from "./ui.tsx";

export type ChooserSettingsTarget = {
  section: SettingsSection;
  accountId?: string;
  focusTroubleshoot?: boolean;
};

/** The account list's content: each account with its settings button, adding an account and choosing another hub. */
export function AccountChooser({
  connection,
  state,
  simulator,
  busy,
  error,
  shown,
  localHubBanner,
  open,
  add,
  disconnect,
  openSettings,
}: {
  connection: Connection;
  state: SessionState;
  simulator: boolean;
  busy: boolean;
  error: string;
  shown: string;
  localHubBanner: string | null;
  open: (item: Account) => void;
  add: () => Promise<void>;
  disconnect: (openSettings?: boolean) => void;
  openSettings: (target: ChooserSettingsTarget) => void;
}) {
  return (
    <>
      <div className="welcome-heading">
        <h1>{state.accounts.length ? t("main.chooseAccount") : t("main.signWechat")}</h1>
        {!state.accounts.length && <p>{simulator ? t("main.createSyntheticAccountTryConnected") : t("main.addWechatAccountGetStarted")}</p>}
      </div>
      {state.signInRequired && <ErrorNotice>{t("main.wechatSignedOutSignAgain")}</ErrorNotice>}
      {localHubBanner && (
        <ErrorNotice>
          {localHubBanner}{" "}
          <button type="button" className="text-button" onClick={() => openSettings({ section: "hubs", focusTroubleshoot: true })}>
            {t("main.troubleshoot")}
          </button>
        </ErrorNotice>
      )}
      {shown && <ErrorNotice>{shown}</ErrorNotice>}
      <div className="login-accounts">
        {state.accounts.map((a) => (
          <div className="profile-row" key={a.id}>
            <button type="button" className="login-account" disabled={busy} onClick={() => void open(a)}>
              <HubAvatar connection={connection} account={a.id} username={a.ownUsername} name={a.alias || a.id} />
              <span>
                <strong>{a.alias || a.id}</strong>
                <small>{a.authenticated ? t("main.openChats") : t("main.signWechat")}</small>
              </span>
              <Icon name="chevron" />
            </button>
            <button
              type="button"
              className="profile-manage"
              aria-label={t("main.manage", { value: a.alias || a.id })}
              title={t("main.manageProfile")}
              disabled={busy}
              onClick={() => openSettings({ section: "accounts", accountId: a.id })}
            >
              <Icon name="settings" />
            </button>
          </div>
        ))}
      </div>
      {error && <ErrorNotice>{error}</ErrorNotice>}
      <button type="button" className="continue-button" disabled={busy} onClick={() => void add()}>
        {busy ? t("main.opening") : t("main.addWechatAccount")} <Icon name="plus" />
      </button>
      <button type="button" className="quiet-button" onClick={() => disconnect(false)}>
        {t("main.connectDifferentAgentWechatHub")}
      </button>
    </>
  );
}
