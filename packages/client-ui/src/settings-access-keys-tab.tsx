import { NativeApiError, type NativeAccessToken, type NativeIssuedAccessToken } from "@agent-wechat/shared";
import { useCallback, useEffect, useRef, useState } from "react";
import { AccessKeyCreateForm } from "./access-key-create-form.tsx";
import { AccessKeyRevealCard } from "./access-key-reveal-card.tsx";
import { classifyTokenStatus, describeTokenAccounts, formatTokenDate, formatTokenLastUsed, isTokenActive } from "./access-keys.ts";
import type { Connection } from "./connection.ts";
import { desktop } from "./desktop.ts";
import { t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { readableError, type Account, type SessionState } from "./session.ts";
import type { DesktopSettingsStore } from "./settings-desktop-store.ts";
import { HubAccessKeyCard } from "./settings-local-daemon-card.tsx";
import { DOCS_CONNECT_WX_URL, DOCS_TOKENS_URL } from "./support-prompt.ts";
import { ErrorNotice, Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "./ui.tsx";

type OwnerAccessState = "owner" | "non-owner" | "unknown";

function NonOwnerAccessKeysView({
  connection,
  accounts,
  activeDesktopConnection,
  desktopStore,
  onSwitchToHubs,
}: {
  connection: Connection;
  accounts: readonly Account[];
  activeDesktopConnection: { id: string; name: string; local: boolean } | undefined;
  desktopStore: DesktopSettingsStore;
  onSwitchToHubs: () => void;
}) {
  return (
    <>
      {connection.auth && (
        <div className="settings-group">
          <div className="settings-group-header">
            <span className="settings-group-eyebrow">{t("accessKeys.currentSessionGroup")}</span>
          </div>
          <div className="settings-card">
            <div className="access-key-row">
              <div className="access-key-row-main">
                <div className="access-key-title-line">
                  <strong>{connection.auth.tokenName || t("accessKeys.scopedKeyFallbackName")}</strong>
                  <span className="settings-badge settings-badge--accent">{t("accessKeys.scopedKeyBadge")}</span>
                </div>
                <div className="access-key-grants-line">
                  <span>{describeTokenAccounts(connection.auth.accounts, accounts)}</span>
                  <span className="access-key-dot" aria-hidden="true">
                    ·
                  </span>
                  {connection.auth.scopes.map((scope) => (
                    <span key={scope} className={`access-key-scope-pill${scope === "admin" ? " access-key-scope-pill--admin" : ""}`}>
                      {scope}
                    </span>
                  ))}
                </div>
                {connection.auth.expiresAt != null && (
                  <div className="access-key-meta-line">{t("accessKeys.expiresOn", { date: formatTokenDate(connection.auth.expiresAt) })}</div>
                )}
              </div>
            </div>
          </div>
        </div>
      )}

      <Notice tone="neutral">
        <NoticeTitle>{t("accessKeys.ownerRequiredTitle")}</NoticeTitle>
        <NoticeDescription>
          {t("accessKeys.ownerRequiredDesc")}{" "}
          <a className="settings-inline-doc-link" href={DOCS_TOKENS_URL} target="_blank" rel="noopener noreferrer">
            {t("desktopUi.tokenDocs")}
            <Icon name="external" />
          </a>
        </NoticeDescription>
        <NoticeAction>
          <button type="button" onClick={onSwitchToHubs}>
            {t("main.switchHub")}
          </button>
        </NoticeAction>
      </Notice>

      {desktop && activeDesktopConnection && !activeDesktopConnection.local && (
        <div className="settings-group">
          <div className="settings-group-header">
            <span className="settings-group-eyebrow">{t("settings.remoteCredentialsTitle", { hub: activeDesktopConnection.name })}</span>
          </div>
          <div className="settings-card">
            <HubAccessKeyCard
              credentialId={activeDesktopConnection.id}
              title={t("desktopUi.accessKey")}
              helpText={t("settings.remoteKeyHelp")}
              docsUrl={DOCS_TOKENS_URL}
              docsLabel={t("desktopUi.tokenDocs")}
              desktopStore={desktopStore}
            />
          </div>
        </div>
      )}
    </>
  );
}

function initialOwnerAccess(connection: Connection, isLocalActive: boolean): OwnerAccessState {
  if (connection.auth) {
    return connection.auth.canManageTokens ? "owner" : "non-owner";
  }
  if (desktop && isLocalActive) return "owner";
  return "unknown";
}

function TokenStatusBadge({ token }: { token: NativeAccessToken }) {
  const status = classifyTokenStatus(token);
  switch (status) {
    case "revoked":
      return <span className="settings-badge">{t("accessKeys.statusRevoked")}</span>;
    case "expired":
      return <span className="settings-badge">{t("accessKeys.statusExpired")}</span>;
    case "expiring_soon":
      return <span className="settings-badge settings-badge--warn">{t("accessKeys.statusExpiringSoon")}</span>;
    case "active":
      return <span className="settings-badge settings-badge--ok">{t("accessKeys.statusActive")}</span>;
  }
}

function AccessKeyRow({
  token,
  accounts,
  revoking,
  revokeBusy,
  onStartRevoke,
  onCancelRevoke,
  onConfirmRevoke,
}: {
  token: NativeAccessToken;
  accounts: readonly Account[];
  revoking: boolean;
  revokeBusy: boolean;
  onStartRevoke: (id: string) => void;
  onCancelRevoke: () => void;
  onConfirmRevoke: (token: NativeAccessToken) => void;
}) {
  const active = isTokenActive(token);
  const identifier = token.tokenPrefix ? `${token.tokenPrefix}…` : t("accessKeys.legacyId", { id: token.id.slice(0, 8) });

  const metaParts: { id: string; text: string }[] = [];
  if (token.createdAt != null) {
    metaParts.push({ id: "created", text: t("accessKeys.createdOn", { date: formatTokenDate(token.createdAt) }) });
  }
  metaParts.push({ id: "lastUsed", text: t("accessKeys.lastUsed", { when: formatTokenLastUsed(token.lastUsedAt) }) });
  if (token.revoked && token.revokedAt != null) {
    metaParts.push({ id: "revoked", text: t("accessKeys.revokedOn", { date: formatTokenDate(token.revokedAt) }) });
  } else if (!active && !token.revoked && token.expiresAt != null) {
    metaParts.push({ id: "expired", text: t("accessKeys.expiredOn", { date: formatTokenDate(token.expiresAt) }) });
  } else if (token.expiresAt != null) {
    metaParts.push({ id: "expires", text: t("accessKeys.expiresOn", { date: formatTokenDate(token.expiresAt) }) });
  } else if (!token.revoked) {
    metaParts.push({ id: "never", text: t("accessKeys.neverExpires") });
  }

  return (
    <div className={`access-key-row${active ? "" : " is-inactive"}`}>
      <div className="access-key-row-top">
        <div className="access-key-row-main">
          <div className="access-key-title-line">
            <strong>{token.name}</strong>
            <TokenStatusBadge token={token} />
            <code className="access-key-prefix">{identifier}</code>
          </div>
          <div className="access-key-grants-line">
            <span>{describeTokenAccounts(token.accounts, accounts)}</span>
            <span className="access-key-dot" aria-hidden="true">
              ·
            </span>
            {token.scopes.map((scope) => (
              <span key={scope} className={`access-key-scope-pill${scope === "admin" ? " access-key-scope-pill--admin" : ""}`}>
                {scope}
              </span>
            ))}
          </div>
          <div className="access-key-meta-line">
            {metaParts.map((part, index) => (
              <span key={part.id}>
                {index > 0 && (
                  <span className="access-key-dot" aria-hidden="true">
                    {" · "}
                  </span>
                )}
                {part.text}
              </span>
            ))}
          </div>
        </div>
        {active && (
          <button type="button" className="secondary settings-danger-btn" disabled={revokeBusy} onClick={() => onStartRevoke(token.id)}>
            {t("accessKeys.revoke")}
          </button>
        )}
      </div>

      {revoking && (
        <div className="access-key-confirm-box" role="alert">
          <strong>{t("accessKeys.revokeConfirmTitle", { name: token.name })}</strong>
          <p>{t("accessKeys.revokeConfirmDesc")}</p>
          <div className="access-key-confirm-actions">
            <button type="button" className="secondary" disabled={revokeBusy} onClick={onCancelRevoke}>
              {t("accountSettings.cancel")}
            </button>
            <button type="button" className="danger" disabled={revokeBusy} onClick={() => onConfirmRevoke(token)}>
              {revokeBusy ? t("accessKeys.revoking") : t("accessKeys.revokeConfirmButton")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

/** Hub-scoped Access keys settings tab for listing, creating, and revoking scoped API tokens. */
export function SettingsAccessKeysTab({
  connection,
  state,
  hubLabel,
  activeAccountId,
  isLocalActive,
  desktopStore,
  onSwitchToHubs,
  onActiveCountChange,
  externalDismissPrompt = false,
  onUnsavedSecretChange,
  onCancelDismissPrompt,
  onSecretDismissed,
}: {
  connection: Connection;
  state: SessionState;
  hubLabel: string;
  activeAccountId?: string;
  isLocalActive: boolean;
  desktopStore: DesktopSettingsStore;
  onSwitchToHubs: () => void;
  onActiveCountChange?: (count: number | null) => void;
  externalDismissPrompt?: boolean;
  onUnsavedSecretChange?: (unsaved: boolean) => void;
  onCancelDismissPrompt?: () => void;
  onSecretDismissed?: () => void;
}) {
  const [ownerAccess, setOwnerAccess] = useState<OwnerAccessState>(() => initialOwnerAccess(connection, isLocalActive));
  const [tokens, setTokens] = useState<NativeAccessToken[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(() => initialOwnerAccess(connection, isLocalActive) !== "non-owner");
  const [loadError, setLoadError] = useState("");
  const [showCreate, setShowCreate] = useState(false);
  const [createdSecret, setCreatedSecret] = useState<NativeIssuedAccessToken | null>(null);
  const [createdSecretSaved, setCreatedSecretSaved] = useState(false);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [revokeBusy, setRevokeBusy] = useState(false);
  const [revokeError, setRevokeError] = useState("");
  const [showInactive, setShowInactive] = useState(false);
  const [statusMessage, setStatusMessage] = useState("");
  const onActiveCountChangeRef = useRef(onActiveCountChange);
  onActiveCountChangeRef.current = onActiveCountChange;
  const onUnsavedSecretChangeRef = useRef(onUnsavedSecretChange);
  onUnsavedSecretChangeRef.current = onUnsavedSecretChange;
  const loadAbortRef = useRef<AbortController | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);

  const loadTokens = useCallback(async () => {
    loadAbortRef.current?.abort();
    if (connection.auth && !connection.auth.canManageTokens) {
      loadAbortRef.current = null;
      setOwnerAccess("non-owner");
      setTokens([]);
      setLoaded(true);
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    loadAbortRef.current = controller;
    const { signal } = controller;
    setLoading(true);
    setLoadError("");
    try {
      const response = await connection.session.client.tokens(signal);
      if (signal.aborted) return;
      const items = response.items ?? [];
      setOwnerAccess("owner");
      setTokens(items);
      setLoaded(true);
    } catch (caught) {
      if (signal.aborted) return;
      if (caught instanceof NativeApiError && (caught.status === 403 || caught.code === "owner_token_required")) {
        setOwnerAccess("non-owner");
        setTokens([]);
        setLoaded(true);
      } else {
        setLoadError(readableError(caught));
      }
    } finally {
      if (!signal.aborted) setLoading(false);
    }
  }, [connection]);

  useEffect(() => {
    const nextAccess = initialOwnerAccess(connection, isLocalActive);
    setOwnerAccess(nextAccess);
    setTokens([]);
    setLoaded(false);
    setShowInactive(false);
    setCreatedSecret(null);
    setCreatedSecretSaved(false);
    setShowCreate(false);
    setRevokingId(null);
    setRevokeError("");
    setStatusMessage("");
    void loadTokens();
    return () => {
      loadAbortRef.current?.abort();
      loadAbortRef.current = null;
      setCreatedSecret(null);
      setCreatedSecretSaved(false);
      onUnsavedSecretChangeRef.current?.(false);
    };
  }, [connection, isLocalActive, loadTokens]);

  function handleCreated(issued: NativeIssuedAccessToken) {
    setShowCreate(false);
    setRevokingId(null);
    setRevokeError("");
    setCreatedSecretSaved(false);
    setCreatedSecret(issued);
    setLoaded(true);
    setTokens((prev) => [issued.grant, ...prev.filter((item) => item.id !== issued.grant.id)]);
  }

  async function handleConfirmRevoke(target: NativeAccessToken) {
    setRevokeBusy(true);
    setRevokeError("");
    setStatusMessage("");
    try {
      await connection.session.client.revokeToken(target.id);
      const revokedAt = Math.floor(Date.now() / 1000);
      setTokens((prev) => prev.map((item) => (item.id === target.id ? { ...item, revoked: true, revokedAt: item.revokedAt ?? revokedAt } : item)));
      setRevokingId(null);
      setStatusMessage(t("accessKeys.revokedNotice", { name: target.name }));
    } catch (caught) {
      setRevokeError(readableError(caught));
    } finally {
      setRevokeBusy(false);
    }
  }

  const activeTokens = tokens.filter((item) => isTokenActive(item));
  const inactiveTokens = tokens.filter((item) => !isTokenActive(item));

  useEffect(() => {
    onUnsavedSecretChangeRef.current?.(Boolean(createdSecret && !createdSecretSaved));
  }, [createdSecret, createdSecretSaved]);

  useEffect(() => {
    if (!createdSecret) return;
    rootRef.current?.closest?.(".settings-content-pane")?.scrollTo?.({ top: 0 });
  }, [createdSecret]);

  useEffect(() => {
    if (!loaded) return;
    onActiveCountChangeRef.current?.(ownerAccess === "owner" ? activeTokens.length : null);
  }, [loaded, ownerAccess, activeTokens.length]);

  const activeDesktopConnection = desktopStore.settings?.connections.find((item) => item.id === desktopStore.settings?.active);
  const canShowOwnerCard = desktop && activeDesktopConnection && (activeDesktopConnection.local ? isLocalActive : true) && ownerAccess === "owner";

  return (
    <div ref={rootRef} className="settings-pane-stack">
      <div className="settings-pane-head">
        <div>
          <h3>{t("accessKeys.title", { hub: hubLabel })}</h3>
          <p className="settings-pane-meta">
            <code className="settings-code-pill">{connection.endpoint}</code>
            <button type="button" className="settings-link-btn" onClick={onSwitchToHubs}>
              {t("settings.switchHubLink")}
            </button>
          </p>
        </div>
        {ownerAccess === "owner" && !createdSecret && (
          <button
            type="button"
            className={`${showCreate ? "secondary" : "primary"} settings-head-btn`}
            disabled={loading}
            onClick={() => {
              setShowCreate((open) => !open);
              setRevokingId(null);
              setStatusMessage("");
            }}
          >
            <Icon name={showCreate ? "close" : "plus"} />
            <span>{showCreate ? t("settings.closeConnectForm") : t("accessKeys.newKey")}</span>
          </button>
        )}
      </div>

      {statusMessage && (
        <p className="access-keys-status-banner" role="status">
          <Icon name="check" />
          <span>{statusMessage}</span>
        </p>
      )}

      {ownerAccess === "non-owner" ? (
        <NonOwnerAccessKeysView
          connection={connection}
          accounts={state.accounts}
          activeDesktopConnection={activeDesktopConnection}
          desktopStore={desktopStore}
          onSwitchToHubs={onSwitchToHubs}
        />
      ) : (
        <>
          {createdSecret && (
            <AccessKeyRevealCard
              issued={createdSecret}
              endpoint={connection.endpoint}
              accounts={state.accounts}
              externalDismissPrompt={externalDismissPrompt}
              onSavedStateChange={setCreatedSecretSaved}
              onCancelDismissPrompt={onCancelDismissPrompt}
              onDone={() => {
                setCreatedSecret(null);
                setCreatedSecretSaved(false);
                onUnsavedSecretChangeRef.current?.(false);
                setStatusMessage(t("accessKeys.secretClearedNotice"));
                onSecretDismissed?.();
              }}
              onStatus={setStatusMessage}
            />
          )}

          {showCreate && !createdSecret && (
            <AccessKeyCreateForm
              connection={connection}
              accounts={state.accounts}
              defaultAccountId={activeAccountId}
              onCreated={handleCreated}
              onCancel={() => setShowCreate(false)}
            />
          )}

          {loadError && (
            <Notice tone="error">
              <NoticeTitle>{t("accessKeys.loadFailedTitle")}</NoticeTitle>
              <NoticeDescription>{loadError}</NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={() => void loadTokens()}>
                  {t("main.tryAgain")}
                </button>
              </NoticeAction>
            </Notice>
          )}

          {revokeError && <ErrorNotice>{revokeError}</ErrorNotice>}

          <div className="settings-group">
            <div className="settings-group-header">
              <span className="settings-group-eyebrow">
                {activeTokens.length > 0 ? t("accessKeys.scopedGroupActiveCount", { count: activeTokens.length }) : t("accessKeys.scopedGroup")}
              </span>
              <a className="settings-inline-doc-link" href={DOCS_TOKENS_URL} target="_blank" rel="noopener noreferrer">
                {t("desktopUi.tokenDocs")}
                <Icon name="external" />
              </a>
            </div>

            {loading ? (
              <div className="settings-card">
                <div className="access-keys-loading">
                  <Spinner size="xs" />
                  <span>{t("accessKeys.loading")}</span>
                </div>
              </div>
            ) : activeTokens.length > 0 ? (
              <div className="settings-card access-keys-list">
                {activeTokens.map((item) => (
                  <AccessKeyRow
                    key={item.id}
                    token={item}
                    accounts={state.accounts}
                    revoking={revokingId === item.id}
                    revokeBusy={revokeBusy}
                    onStartRevoke={(id) => {
                      setRevokingId(id);
                      setRevokeError("");
                      setStatusMessage("");
                    }}
                    onCancelRevoke={() => {
                      setRevokingId(null);
                      setRevokeError("");
                    }}
                    onConfirmRevoke={(target) => void handleConfirmRevoke(target)}
                  />
                ))}
              </div>
            ) : !loadError ? (
              <div className="settings-card settings-empty-card">
                <span className="access-keys-empty-icon" aria-hidden="true">
                  <Icon name="key" />
                </span>
                <strong>{t("accessKeys.emptyTitle")}</strong>
                <p>{t("accessKeys.emptyDescription")}</p>
                {!showCreate && !createdSecret && (
                  <button
                    type="button"
                    className="primary"
                    onClick={() => {
                      setShowCreate(true);
                      setStatusMessage("");
                    }}
                  >
                    <Icon name="plus" />
                    <span>{t("accessKeys.createSubmit")}</span>
                  </button>
                )}
              </div>
            ) : null}

            {inactiveTokens.length > 0 && (
              <>
                <button type="button" className="access-keys-inactive-toggle" aria-expanded={showInactive} onClick={() => setShowInactive((open) => !open)}>
                  <span>
                    {showInactive
                      ? t("accessKeys.hideInactive", { count: inactiveTokens.length })
                      : t("accessKeys.showInactive", { count: inactiveTokens.length })}
                  </span>
                  <Icon name={showInactive ? "down" : "chevron"} />
                </button>
                {showInactive && (
                  <div className="settings-card access-keys-list">
                    {inactiveTokens.map((item) => (
                      <AccessKeyRow
                        key={item.id}
                        token={item}
                        accounts={state.accounts}
                        revoking={false}
                        revokeBusy={false}
                        onStartRevoke={() => {}}
                        onCancelRevoke={() => {}}
                        onConfirmRevoke={() => {}}
                      />
                    ))}
                  </div>
                )}
              </>
            )}
          </div>

          {canShowOwnerCard && activeDesktopConnection && (
            <div className="settings-group">
              <div className="settings-group-header">
                <span className="settings-group-eyebrow">{t("accessKeys.ownerKeyGroup")}</span>
              </div>
              <div className="settings-card">
                <HubAccessKeyCard
                  credentialId={activeDesktopConnection.id}
                  title={t("accessKeys.ownerKeyTitle")}
                  badge={t("accessKeys.fullAccessBadge")}
                  helpText={activeDesktopConnection.local ? t("settings.localKeyHelp") : t("accessKeys.ownerRemoteHelp")}
                  docsUrl={activeDesktopConnection.local ? DOCS_CONNECT_WX_URL : DOCS_TOKENS_URL}
                  docsLabel={activeDesktopConnection.local ? t("desktopUi.setupGuide") : t("desktopUi.tokenDocs")}
                  desktopStore={desktopStore}
                />
              </div>
            </div>
          )}

          {desktop && desktopStore.notice && (
            <p className="settings-status-note" role="status">
              {desktopStore.notice}
            </p>
          )}
          {desktop && desktopStore.error && (
            <p role="alert" className="connection-error">
              {desktopStore.error}
            </p>
          )}
        </>
      )}
    </div>
  );
}
