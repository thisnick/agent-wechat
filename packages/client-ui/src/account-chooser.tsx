import { t } from "./i18n.ts";
import type { Connection } from "./connection.ts";
import type { Account, HubSession, SessionState } from "./session.ts";
import { ErrorNotice, Icon } from "./ui.tsx";
import { HubAvatar } from "./avatars.tsx";
import { ProfileDialog } from "./account-settings.tsx";

/** The account list's content: each account with its settings button, adding an account and choosing another hub. */
export function AccountChooser({
  connection,
  session,
  state,
  simulator,
  busy,
  error,
  shown,
  localHubBanner,
  managed,
  setManaged,
  open,
  add,
  disconnect,
}: {
  connection: Connection;
  session: HubSession;
  state: SessionState;
  simulator: boolean;
  busy: boolean;
  error: string;
  shown: string;
  localHubBanner: string | null;
  managed: string | null;
  setManaged: (id: string | null) => void;
  open: (item: Account) => void;
  add: () => Promise<void>;
  disconnect: (openSettings?: boolean) => void;
}) {
  return (
    <>
      <div className="welcome-heading">
        <h1>
          {state.accounts.length
            ? t("main.chooseAccount")
            : t("main.signWechat")}
        </h1>
        {!state.accounts.length && (
          <p>
            {simulator
              ? t("main.createSyntheticAccountTryConnected")
              : t("main.addWechatAccountGetStarted")}
          </p>
        )}
      </div>
      {state.signInRequired && (
        <ErrorNotice>
          {t("main.wechatSignedOutSignAgain")}
        </ErrorNotice>
      )}
      {localHubBanner && (
        <ErrorNotice>
          {localHubBanner}{" "}
          <button
            type="button"
            className="text-button"
            onClick={() => disconnect(true)}
          >
            {t("main.troubleshoot")}
          </button>
        </ErrorNotice>
      )}
      {shown && <ErrorNotice>{shown}</ErrorNotice>}
      <div className="login-accounts">
        {state.accounts.map((a) => (
          <div className="profile-row" key={a.id}>
            <button
              className="login-account"
              disabled={busy}
              onClick={() => void open(a)}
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
                    ? t("main.openChats")
                    : t("main.signWechat")}
                </small>
              </span>
              <Icon name="chevron" />
            </button>
            <button
              className="profile-manage"
              aria-label={t("main.manage", { value: a.alias || a.id })}
              title={t("main.manageProfile")}
              disabled={busy}
              onClick={() => setManaged(a.id)}
            >
              <Icon name="settings" />
            </button>
          </div>
        ))}
      </div>
      {managed && state.accounts.some((a) => a.id === managed) && (
        <ProfileDialog
          connection={connection}
          account={state.accounts.find((a) => a.id === managed)!}
          close={() => setManaged(null)}
          signedOut={() => {
            session.deactivate(managed);
            setManaged(null);
          }}
          removed={() => {
            session.deactivate(managed);
            void connection.clearCache(managed);
            setManaged(null);
          }}
          signedIn={() => {
            const a = state.accounts.find((a) => a.id === managed);
            setManaged(null);
            if (a) void open(a);
          }}
        />
      )}
      {error && <ErrorNotice>{error}</ErrorNotice>}
      <button
        className="continue-button"
        disabled={busy}
        onClick={() => void add()}
      >
        {busy
          ? t("main.opening")
          : t("main.addWechatAccount")}{" "}
        <Icon name="plus" />
      </button>
      <button className="quiet-button" onClick={() => disconnect(false)}>
        {t("main.connectDifferentAgentWechatHub")}
      </button>
    </>
  );
}
