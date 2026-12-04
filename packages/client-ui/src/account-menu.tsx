import { t } from "./i18n.ts";
import type { Connection } from "./connection.ts";
import type { SessionState } from "./session.ts";
import { Icon } from "./ui.tsx";
import { HubAvatar } from "./avatars.tsx";
import { router } from "./router.ts";

/** The menu of the rail's account button: the WeChat accounts on this hub, and adding or choosing one. */
export function AccountMenu({
  connection,
  state,
  here,
  setAccountMenu,
  switchAccount,
  addAccount,
  addingAccount,
}: {
  connection: Connection;
  state: SessionState;
  here: { server: string; account: string };
  setAccountMenu: (open: boolean) => void;
  switchAccount: (replace?: boolean) => void;
  addAccount: () => void;
  addingAccount: boolean;
}) {
  return (
    <div
      className="account-menu"
      role="dialog"
      aria-label={t("main.switchAccount")}
    >
      <div className="eyebrow">{t("main.wechatAccounts")}</div>
      {state.accounts.map((a) => (
        <button
          key={a.id}
          className={`account-option ${
            a.id === state.account ? "selected" : ""
          }`}
          onClick={() => {
            setAccountMenu(false);
            if (a.authenticated) router.push({ name: "chats", server: here.server, account: a.id });
            else switchAccount();
          }}
        >
          <HubAvatar
            connection={connection}
            account={a.id}
            username={a.ownUsername}
            name={a.alias || a.id}
          />
          <span>
            <strong>{a.alias || a.id}</strong>
            <small>
              {a.authenticated
                ? t("main.signed")
                : t("main.signNeeded")}
            </small>
          </span>
        </button>
      ))}
      <button
        className="account-option account-action"
        disabled={addingAccount}
        onClick={() => {
          setAccountMenu(false);
          addAccount();
        }}
      >
        <Icon name="plus" />{" "}
        <span>
          {addingAccount
            ? t("main.opening")
            : t("main.addWechatAccount")}
        </span>
      </button>
      <button
        className="account-option account-action"
        onClick={() => switchAccount()}
      >
        <Icon name="people" />{" "}
        <span>{t("main.chooseAccount")}</span>
      </button>
    </div>
  );
}
