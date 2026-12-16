import { AccountSettings } from "./account-settings.tsx";
import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import type { Account, SessionState } from "./session.ts";
import { Icon } from "./ui.tsx";

export function SettingsAccountsTab({
  connection,
  state,
  hubLabel,
  activeAccountId,
  selectedAccountId,
  onSelectAccount,
  onOpenAccount,
  onAddAccount,
  addingAccount,
  onAccountSignedOut,
  onAccountRemoved,
  onAccountSignOutPending,
  onSwitchToHubs,
  onOpenGeneral,
}: {
  connection: Connection;
  state: SessionState;
  hubLabel: string;
  activeAccountId?: string;
  selectedAccountId: string | null;
  onSelectAccount: (accountId: string) => void;
  onOpenAccount: (account: Account) => void;
  onAddAccount: () => void;
  addingAccount?: boolean;
  onAccountSignedOut: (account: Account) => void;
  onAccountRemoved: (account: Account) => void;
  onAccountSignOutPending?: (account: Account, pending: boolean) => void;
  onSwitchToHubs: () => void;
  onOpenGeneral: () => void;
}) {
  const selectedAccount =
    (selectedAccountId ? state.accounts.find((item) => item.id === selectedAccountId) : undefined) ??
    (activeAccountId ? state.accounts.find((item) => item.id === activeAccountId) : undefined) ??
    state.accounts[0];

  return (
    <div className="settings-pane-stack">
      <div className="settings-pane-head">
        <div>
          <h3>{t("settings.accountsTitle", { hub: hubLabel })}</h3>
          <p className="settings-pane-meta">
            <code className="settings-code-pill">{connection.endpoint}</code>
            <button type="button" className="settings-link-btn" onClick={onSwitchToHubs}>
              {t("settings.switchHubLink")}
            </button>
          </p>
        </div>
        <button type="button" className="secondary settings-head-btn" disabled={addingAccount} onClick={onAddAccount}>
          <Icon name="plus" />
          <span>{addingAccount ? t("main.opening") : t("settings.addAccount")}</span>
        </button>
      </div>

      {state.accounts.length === 0 ? (
        <div className="settings-card settings-empty-card">
          <strong>{t("settings.noAccountsTitle")}</strong>
          <p>{t("settings.noAccountsDescription")}</p>
          <button type="button" className="primary" disabled={addingAccount} onClick={onAddAccount}>
            {addingAccount ? t("main.opening") : t("main.addWechatAccount")}
          </button>
        </div>
      ) : (
        <>
          <section className="settings-selectable-list" aria-label={t("settings.accountsListLabel", { hub: hubLabel })}>
            {state.accounts.map((item) => {
              const displayName = item.alias || item.id;
              const isSelected = selectedAccount?.id === item.id;
              const isCurrent = activeAccountId === item.id;
              return (
                <div key={item.id} className={`settings-selectable-item${isSelected ? " is-selected" : ""}`}>
                  <button type="button" className="settings-selectable-trigger" aria-pressed={isSelected} onClick={() => onSelectAccount(item.id)}>
                    <HubAvatar connection={connection} account={item.id} username={item.ownUsername} name={displayName} />
                    <span className="settings-selectable-meta">
                      <span className="settings-selectable-title">
                        <strong>{displayName}</strong>
                        {isCurrent && <span className="settings-badge settings-badge--accent">{t("settings.currentAccount")}</span>}
                        <span className={`settings-badge ${item.authenticated ? "settings-badge--ok" : ""}`}>
                          {item.authenticated ? t("accountSettings.signed") : t("accountSettings.signedOut")}
                        </span>
                      </span>
                      <span className="settings-selectable-sub">{item.ownUsername || item.id}</span>
                    </span>
                  </button>
                  {!isCurrent && (
                    <div className="settings-selectable-actions">
                      <button
                        type="button"
                        className={`${item.authenticated ? "secondary" : "primary"} settings-account-action-btn`}
                        onClick={() => onOpenAccount(item)}
                      >
                        {item.authenticated ? t("settings.openChats") : t("main.sign")}
                      </button>
                    </div>
                  )}
                </div>
              );
            })}
          </section>

          {selectedAccount && (
            <AccountSettings
              key={selectedAccount.id}
              connection={connection}
              account={selectedAccount}
              hubLabel={hubLabel}
              signedOut={() => onAccountSignedOut(selectedAccount)}
              removed={() => onAccountRemoved(selectedAccount)}
              signedIn={!selectedAccount.authenticated ? () => onOpenAccount(selectedAccount) : undefined}
              onSignOutPending={(pending) => onAccountSignOutPending?.(selectedAccount, pending)}
              onOpenGeneral={onOpenGeneral}
            />
          )}
        </>
      )}
    </div>
  );
}
