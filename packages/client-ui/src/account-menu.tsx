import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { router } from "./router.ts";
import type { Account, SessionState } from "./session.ts";
import { Icon } from "./ui.tsx";

/** The menu of the rail's account button: the WeChat accounts on this hub, adding one, or managing accounts in Settings. */
export function AccountMenu({
  connection,
  state,
  here,
  setAccountMenu,
  openAccount,
  manageAccounts,
  addAccount,
  addingAccount,
}: {
  connection: Connection;
  state: SessionState;
  here: { server: string; account: string };
  setAccountMenu: (open: boolean) => void;
  openAccount: (account: Account) => void;
  manageAccounts: () => void;
  addAccount: () => void;
  addingAccount: boolean;
}) {
  return (
    <div className="account-menu" role="dialog" aria-label={t("main.switchAccount")}>
      <button
        type="button"
        className="account-option account-action"
        onClick={() => {
          setAccountMenu(false);
          router.push({ name: "me", ...here });
        }}
      >
        <Icon name="user" /> <span>{t("me.personalProfileTab")}</span>
      </button>
      <div className="eyebrow">{t("main.wechatAccounts")}</div>
      {state.accounts.map((a) => (
        <button
          key={a.id}
          type="button"
          className={`account-option ${a.id === state.account ? "selected" : ""}`}
          onClick={() => {
            setAccountMenu(false);
            if (a.authenticated) router.push({ name: "chats", server: here.server, account: a.id });
            else openAccount(a);
          }}
        >
          <HubAvatar connection={connection} account={a.id} username={a.ownUsername} name={a.alias || a.id} />
          <span>
            <strong>{a.alias || a.id}</strong>
            <small>{a.authenticated ? t("main.signed") : t("main.signNeeded")}</small>
          </span>
        </button>
      ))}
      <button
        type="button"
        className="account-option account-action"
        disabled={addingAccount}
        onClick={() => {
          setAccountMenu(false);
          addAccount();
        }}
      >
        <Icon name="plus" /> <span>{addingAccount ? t("main.opening") : t("main.addWechatAccount")}</span>
      </button>
      <button
        type="button"
        className="account-option account-action"
        onClick={() => {
          setAccountMenu(false);
          manageAccounts();
        }}
      >
        <Icon name="settings" /> <span>{t("settings.manageAccounts")}</span>
      </button>
    </div>
  );
}
