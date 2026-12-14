import { useEffect, useId, useRef, useState } from "react";
import { NativeApiError } from "@agent-wechat/shared";
import { AccountNotifications } from "./account-notifications.tsx";
import type { Connection } from "./connection.ts";
import { richText, t } from "./i18n.ts";
import { LocalCacheSettings } from "./local-cache-settings.tsx";
import { MediaDownloadSettings } from "./media-download-settings.tsx";
import { canRemoveProfile, profileRemovalName } from "./profile-removal.ts";
import type { Account } from "./session.ts";
import { pause, readableError } from "./session.ts";

export function AccountSettings({
  connection,
  account,
  hubLabel,
  signedOut,
  removed,
  signedIn,
  onSignOutPending,
  onOpenGeneral,
}: {
  connection: Connection;
  account: Account;
  hubLabel: string;
  signedOut: () => void;
  removed: () => void;
  signedIn?: () => void;
  onSignOutPending?: (pending: boolean) => void;
  onOpenGeneral?: () => void;
}) {
  const aliasId = useId();
  const removeConfirmId = useId();
  const displayName = profileRemovalName(account);
  const [alias, setAlias] = useState(displayName);
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [removing, setRemoving] = useState(false);
  const [signOutRequired, setSignOutRequired] = useState(false);
  const [confirmation, setConfirmation] = useState("");
  const [uncertain, setUncertain] = useState(false);
  const lifetime = useRef(new AbortController());
  const signOutPendingRef = useRef(false);
  const onSignOutPendingRef = useRef(onSignOutPending);
  onSignOutPendingRef.current = onSignOutPending;

  useEffect(() => {
    setAlias(displayName);
  }, [displayName]);

  useEffect(
    () => () => {
      lifetime.current.abort();
      if (signOutPendingRef.current) {
        signOutPendingRef.current = false;
        onSignOutPendingRef.current?.(false);
      }
    },
    [],
  );

  async function remove() {
    if (busy || !canRemoveProfile(account, confirmation)) return;
    setBusy(true);
    setNotice("");
    try {
      await connection.session.client.removeAccount(account.id, account.id);
      connection.incomingMedia.clear(account.id);
      connection.avatars.clear(account.id);
      connection.session.deactivate(account.id);
      void connection.clearCache(account.id);
      removed();
      await connection.session.accounts();
    } catch (error) {
      if (!lifetime.current.signal.aborted) {
        if (error instanceof NativeApiError && error.code === "account_sign_out_required") {
          // Saved credentials can exist even when this daemon has not validated
          // a connection yet. Offer sign-out before retrying removal.
          setSignOutRequired(true);
          setRemoving(false);
          setConfirmation("");
        }
        setNotice(readableError(error));
      }
    } finally {
      if (!lifetime.current.signal.aborted) setBusy(false);
    }
  }

  async function rename() {
    setBusy(true);
    setNotice("");
    try {
      await connection.session.client.updateAccount(account.id, {
        alias: alias.trim(),
      });
      await connection.session.accounts();
      if (!lifetime.current.signal.aborted) setNotice(t("accountSettings.accountNameSaved"));
    } catch (error) {
      if (!lifetime.current.signal.aborted) setNotice(readableError(error));
    } finally {
      if (!lifetime.current.signal.aborted) setBusy(false);
    }
  }

  async function logout() {
    setBusy(true);
    setNotice(t("accountSettings.signingOut"));
    signOutPendingRef.current = true;
    onSignOutPendingRef.current?.(true);
    try {
      const operation = await connection.logout(account.id);
      const deadline = Date.now() + 90000;
      while (!lifetime.current.signal.aborted && Date.now() < deadline) {
        const current = await connection.session.client.operation(account.id, operation.id, lifetime.current.signal);
        if (current.state === "succeeded") {
          signOutPendingRef.current = false;
          connection.incomingMedia.clear(account.id);
          connection.avatars.clear(account.id);
          setConfirm(false);
          setSignOutRequired(false);
          setNotice("");
          signedOut();
          await connection.session.accounts();
          return;
        }
        if (["failed", "cancelled", "rejected", "needs_review"].includes(current.state)) {
          signOutPendingRef.current = false;
          onSignOutPendingRef.current?.(false);
          setUncertain(true);
          setNotice(t("accountSettings.signOutCouldNotFully"));
          return;
        }
        await pause(700, lifetime.current.signal);
      }
      if (!lifetime.current.signal.aborted) {
        signOutPendingRef.current = false;
        onSignOutPendingRef.current?.(false);
        setUncertain(true);
        setNotice(t("accountSettings.signOutStillPendingCheck"));
      }
    } catch (error) {
      if (!lifetime.current.signal.aborted) {
        signOutPendingRef.current = false;
        onSignOutPendingRef.current?.(false);
        setUncertain(true);
        setNotice(readableError(error));
      }
    } finally {
      if (!lifetime.current.signal.aborted) setBusy(false);
    }
  }

  return (
    <section className="account-settings" aria-label={t("accountSettings.accountSettings")}>
      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{t("settings.accountHubSettingsTitle", { name: displayName, hub: hubLabel })}</span>
          <span className="settings-group-scope">{t("settings.scopeSavedOnHub")}</span>
        </div>
        <div className="settings-card">
          <form
            className="settings-form-row"
            onSubmit={(event) => {
              event.preventDefault();
              void rename();
            }}
          >
            <label htmlFor={aliasId}>{t("accountSettings.accountName")}</label>
            <div className="account-name">
              <input
                id={aliasId}
                value={alias}
                onChange={(event) => setAlias(event.target.value)}
                maxLength={64}
                pattern="[A-Za-z0-9_-]+"
                required
                disabled={busy}
              />
              <button type="submit" className="secondary" disabled={busy || alias.trim() === displayName}>
                {t("accountSettings.save")}
              </button>
            </div>
            <small>{t("accountSettings.lettersNumbersHyphensUnderscores")}</small>
          </form>
          <div className="settings-form-row">
            <MediaDownloadSettings connection={connection} account={account.id} />
          </div>
        </div>
      </div>

      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{t("settings.accountLocalSettingsTitle", { name: displayName })}</span>
          <span className="settings-group-scope">{t("settings.scopeLocalOnly")}</span>
        </div>
        <div className="settings-card">
          <AccountNotifications
            key={JSON.stringify([connection.desktopId, connection.cache.namespace[1], account.id])}
            connection={connection}
            account={account.id}
            onOpenGeneral={onOpenGeneral}
          />
          <LocalCacheSettings connection={connection} account={account.id} />
        </div>
      </div>

      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{t("settings.accountSessionTitle", { name: displayName })}</span>
          <span className="settings-group-scope">{t("settings.scopeHubLifecycle")}</span>
        </div>
        <div className="settings-card settings-card--danger">
          {(account.authenticated || signOutRequired) && (
            <div className="settings-lifecycle-row">
              {confirm ? (
                <div className="signout-confirm">
                  <p>
                    {richText("accountSettings.signOutConfirm", {
                      name: <strong>{displayName}</strong>,
                    })}
                  </p>
                  <div className="attachment-actions">
                    <button type="button" className="secondary" disabled={busy} onClick={() => setConfirm(false)}>
                      {t("accountSettings.keepSigned")}
                    </button>
                    <button type="button" className="primary" disabled={busy} onClick={() => void logout()}>
                      {busy ? t("accountSettings.signingOut") : uncertain ? t("accountSettings.checkSignOutStatus") : t("accountSettings.signOut2")}
                    </button>
                  </div>
                </div>
              ) : (
                <div className="setting">
                  <span>
                    <strong>{t("accountSettings.signOutWechat")}</strong>
                    <small>{t("settings.signOutHubHelp", { name: displayName, hub: hubLabel })}</small>
                  </span>
                  <button type="button" className="secondary signout-button" disabled={busy} onClick={() => setConfirm(true)}>
                    {t("accountSettings.signOut2")}
                  </button>
                </div>
              )}
            </div>
          )}

          {!account.authenticated && signedIn && !removing && (
            <div className="setting">
              <span>
                <strong>{t("accountSettings.signedOut")}</strong>
                <small>{t("settings.signedOutSummary", { hub: hubLabel })}</small>
              </span>
              <button type="button" className="primary" disabled={busy} onClick={signedIn}>
                {t("accountSettings.signWechat")}
              </button>
            </div>
          )}

          <div className="profile-removal">
            {removing ? (
              <form
                onSubmit={(event) => {
                  event.preventDefault();
                  void remove();
                }}
              >
                <h3>{t("accountSettings.remove", { name: displayName })}</h3>
                <p>{t("accountSettings.removesProfileAgentWechatHub")}</p>
                <label htmlFor={removeConfirmId}>
                  {richText("accountSettings.typeToConfirm", {
                    name: <strong>{displayName}</strong>,
                  })}
                </label>
                <input
                  id={removeConfirmId}
                  autoFocus
                  autoComplete="off"
                  spellCheck={false}
                  value={confirmation}
                  disabled={busy}
                  onChange={(event) => setConfirmation(event.target.value)}
                />
                <div className="recall-confirm-actions">
                  <button
                    type="button"
                    className="secondary"
                    disabled={busy}
                    onClick={() => {
                      setRemoving(false);
                      setConfirmation("");
                    }}
                  >
                    {t("accountSettings.cancel")}
                  </button>
                  <button type="submit" className="danger" disabled={busy || !canRemoveProfile(account, confirmation)}>
                    {busy ? t("accountSettings.removing") : t("accountSettings.removeProfile")}
                  </button>
                </div>
              </form>
            ) : (
              <div className="setting">
                <span>
                  <strong>{t("accountSettings.removeProfile")}</strong>
                  <small>
                    {account.authenticated || signOutRequired
                      ? t("accountSettings.signOutBeforeRemovingProfile")
                      : t("accountSettings.removesProfileAgentWechatHub")}
                  </small>
                </span>
                <button
                  type="button"
                  className="danger-text"
                  disabled={busy || account.authenticated || signOutRequired}
                  onClick={() => {
                    setRemoving(true);
                    setConfirmation("");
                    setNotice("");
                  }}
                >
                  {t("accountSettings.removeProfile")}
                </button>
              </div>
            )}
          </div>
        </div>
      </div>

      {notice && (
        <p className="account-notice" role="status">
          {notice}
        </p>
      )}
    </section>
  );
}
