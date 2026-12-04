import { t } from "./i18n.ts";
import type { Account, HubSession, SessionState } from "./session.ts";
import { router } from "./router.ts";

/** The notices under the chat header: a local hub problem or hub error, why the address changed, a group you left and a signed-out account. */
export function ChatBanners({
  session,
  state,
  account,
  here,
  localHubBanner,
  setFocusTroubleshoot,
  shownNotice,
  dismissNotice,
  routeThread,
  leftGroup,
  switchAccount,
}: {
  session: HubSession;
  state: SessionState;
  account: Account | undefined;
  here: { server: string; account: string };
  localHubBanner: string | null;
  setFocusTroubleshoot: (focus: boolean) => void;
  shownNotice: string;
  dismissNotice: () => void;
  routeThread: string | null;
  leftGroup: boolean;
  switchAccount: (replace?: boolean) => void;
}) {
  return (
    <>
      {localHubBanner ? (
        <div className="banner" role="alert">
          {localHubBanner}
          <button
            type="button"
            onClick={() => {
              setFocusTroubleshoot(true);
              router.push({ name: "settings", ...here });
            }}
          >
            {t("main.troubleshoot")}
          </button>
        </div>
      ) : state.error ? (
        <div className="banner" role="alert">
          {state.error}
          <button
            onClick={() => {
              session.clearError();
              void session.refresh().catch(() => {});
            }}
          >
            {t("main.refresh")}
          </button>
        </div>
      ) : null}
      {shownNotice && routeThread && (
        <div className="banner route-notice" role="status">
          {shownNotice}
          <button onClick={dismissNotice}>{t("main.dismiss")}</button>
        </div>
      )}
      {leftGroup && (
        <div className="banner">
          {t("main.noLongerGroupCachedHistory")}
        </div>
      )}
      {account?.authenticated === false && (
        <div className="banner">
          {t("main.signWechatAgainSendMessages")}
          <button onClick={() => switchAccount}>{t("main.sign")}</button>
        </div>
      )}
    </>
  );
}
