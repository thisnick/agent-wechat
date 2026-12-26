import type { NativeIssuedAccessToken, TokenScope } from "@agent-wechat/shared";
import { useId, useState, type FormEvent } from "react";
import {
  ACCESS_KEY_PRESETS,
  ALL_TOKEN_SCOPES,
  computeExpiresAt,
  defaultCustomExpiryDate,
  matchingPreset,
  orderScopes,
  validateTokenNameInput,
  type AccessKeyExpiryOption,
  type AccessKeyPresetId,
} from "./access-keys.ts";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { readableError, type Account } from "./session.ts";
import { ErrorNotice, Notice, NoticeDescription, NoticeTitle } from "./ui.tsx";

function presetLabel(id: AccessKeyPresetId): string {
  switch (id) {
    case "read":
      return t("accessKeys.presetReadOnly");
    case "read-media":
      return t("accessKeys.presetReadMedia");
    case "agent":
      return t("accessKeys.presetAgent");
    case "calls":
      return t("accessKeys.presetCallsOnly");
  }
}

function scopeLabel(scope: TokenScope): string {
  switch (scope) {
    case "read":
      return t("accessKeys.scopeReadLabel");
    case "media":
      return t("accessKeys.scopeMediaLabel");
    case "send":
      return t("accessKeys.scopeSendLabel");
    case "read-state":
      return t("accessKeys.scopeReadStateLabel");
    case "login":
      return t("accessKeys.scopeLoginLabel");
    case "calls":
      return t("accessKeys.scopeCallsLabel");
    case "admin":
      return t("accessKeys.scopeAdminLabel");
    case "unsafe-rpc":
    case "unsafe-read":
    case "unsafe-save":
      return scope;
  }
}

function scopeDescription(scope: TokenScope): string {
  switch (scope) {
    case "read":
      return t("accessKeys.scopeReadDesc");
    case "media":
      return t("accessKeys.scopeMediaDesc");
    case "send":
      return t("accessKeys.scopeSendDesc");
    case "read-state":
      return t("accessKeys.scopeReadStateDesc");
    case "login":
      return t("accessKeys.scopeLoginDesc");
    case "calls":
      return t("accessKeys.scopeCallsDesc");
    case "admin":
      return t("accessKeys.scopeAdminDesc");
    case "unsafe-rpc":
    case "unsafe-read":
    case "unsafe-save":
      return "";
  }
}

/** Inline form for creating a scoped access key on the active hub. */
export function AccessKeyCreateForm({
  connection,
  accounts,
  defaultAccountId,
  onCreated,
  onCancel,
}: {
  connection: Connection;
  accounts: readonly Account[];
  defaultAccountId?: string;
  onCreated: (issued: NativeIssuedAccessToken) => void;
  onCancel: () => void;
}) {
  const nameId = useId();
  const expiryId = useId();
  const customDateId = useId();

  const initialSelected = defaultAccountId && accounts.some((a) => a.id === defaultAccountId) ? [defaultAccountId] : accounts[0] ? [accounts[0].id] : [];

  const [name, setName] = useState("");
  const [accountMode, setAccountMode] = useState<"selected" | "all">(() => (accounts.length > 0 ? "selected" : "all"));
  const [selectedAccounts, setSelectedAccounts] = useState<string[]>(initialSelected);
  const [scopes, setScopes] = useState<TokenScope[]>(["read"]);
  const [expiryOption, setExpiryOption] = useState<AccessKeyExpiryOption>("never");
  const [customDate, setCustomDate] = useState<string>(() => defaultCustomExpiryDate());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const currentPreset = matchingPreset(scopes);
  const hasAdmin = scopes.includes("admin");

  function toggleAccount(accountId: string, checked: boolean) {
    setError("");
    setSelectedAccounts((prev) => (checked ? [...new Set([...prev, accountId])] : prev.filter((id) => id !== accountId)));
  }

  function toggleScope(scope: TokenScope, checked: boolean) {
    setError("");
    setScopes((prev) => orderScopes(checked ? [...prev, scope] : prev.filter((item) => item !== scope)));
  }

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    setError("");

    const nameError = validateTokenNameInput(name);
    if (nameError) {
      setError(nameError);
      return;
    }

    const targetAccounts = accountMode === "all" ? ["*"] : selectedAccounts.filter((id) => accounts.some((a) => a.id === id));
    if (targetAccounts.length === 0) {
      setError(t("accessKeys.validationAccountsRequired"));
      return;
    }
    if (scopes.length === 0) {
      setError(t("accessKeys.validationScopesRequired"));
      return;
    }

    const expiry = computeExpiresAt(expiryOption, customDate);
    if (expiry.error) {
      setError(expiry.error);
      return;
    }

    setBusy(true);
    try {
      const issued = await connection.session.client.issueToken({
        name: name.trim(),
        accounts: targetAccounts,
        scopes: orderScopes(scopes),
        ...(expiry.expiresAt !== undefined ? { expiresAt: expiry.expiresAt } : {}),
      });
      onCreated(issued);
    } catch (caught) {
      setError(readableError(caught));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="access-key-create-form" onSubmit={(event) => void handleSubmit(event)} noValidate>
      <div className="access-key-create-head">
        <h4>{t("accessKeys.createTitle")}</h4>
        <span className="access-key-hint">{t("accessKeys.createSubtitle")}</span>
      </div>

      <div className="access-key-field">
        <div className="access-key-field-label">
          <label htmlFor={nameId}>{t("accessKeys.nameLabel")}</label>
          <span className="access-key-hint">{t("accessKeys.nameHint")}</span>
        </div>
        <input
          id={nameId}
          type="text"
          value={name}
          onChange={(event) => {
            setName(event.target.value);
            if (error) setError("");
          }}
          placeholder={t("accessKeys.namePlaceholder")}
          autoComplete="off"
          disabled={busy}
        />
      </div>

      <div className="access-key-field">
        <span className="access-key-field-label">{t("accessKeys.accountsLabel")}</span>
        <div className="access-key-account-mode">
          <button
            type="button"
            className={`access-key-mode-btn${accountMode === "selected" ? " is-selected" : ""}`}
            aria-pressed={accountMode === "selected"}
            disabled={busy || accounts.length === 0}
            onClick={() => {
              setAccountMode("selected");
              setError("");
            }}
          >
            <strong>{t("accessKeys.selectedAccountsTitle")}</strong>
            <small>{t("accessKeys.selectedAccountsHelp")}</small>
          </button>
          <button
            type="button"
            className={`access-key-mode-btn${accountMode === "all" ? " is-selected" : ""}`}
            aria-pressed={accountMode === "all"}
            disabled={busy}
            onClick={() => {
              setAccountMode("all");
              setError("");
            }}
          >
            <strong>{t("accessKeys.allAccountsTitle")}</strong>
            <small>{t("accessKeys.allAccountsHelp")}</small>
          </button>
        </div>

        {accountMode === "selected" && accounts.length > 0 ? (
          <div className="access-key-check-list">
            {accounts.map((item) => (
              <label key={item.id} className="access-key-account-check">
                <input
                  type="checkbox"
                  checked={selectedAccounts.includes(item.id)}
                  disabled={busy}
                  onChange={(event) => toggleAccount(item.id, event.target.checked)}
                />
                <span className="access-key-account-meta">
                  <strong>{item.alias || item.id}</strong>
                  <code>{item.id}</code>
                  <span className={`settings-badge${item.authenticated ? " settings-badge--ok" : ""}`}>
                    {item.authenticated ? t("accountSettings.signed") : t("accountSettings.signedOut")}
                  </span>
                </span>
              </label>
            ))}
          </div>
        ) : (
          <span className="access-key-hint">{accounts.length === 0 ? t("accessKeys.noAccountsWildcardHint") : t("accessKeys.allAccountsFutureHint")}</span>
        )}
      </div>

      <div className="access-key-field">
        <div className="access-key-field-label">
          <span>{t("accessKeys.permissionsLabel")}</span>
          <span className="access-key-hint">{t("accessKeys.permissionsHint")}</span>
        </div>
        <fieldset className="access-key-preset-bar" aria-label={t("accessKeys.presetsLabel")}>
          {ACCESS_KEY_PRESETS.map((preset) => (
            <button
              key={preset.id}
              type="button"
              className={`access-key-preset-pill${currentPreset === preset.id ? " is-active" : ""}`}
              aria-pressed={currentPreset === preset.id}
              disabled={busy}
              onClick={() => {
                setScopes([...preset.scopes]);
                setError("");
              }}
            >
              {presetLabel(preset.id)}
            </button>
          ))}
          <span className={`access-key-preset-custom${currentPreset === "custom" ? " is-active" : ""}`}>{t("accessKeys.presetCustom")}</span>
        </fieldset>

        <div className="access-key-scope-grid">
          {ALL_TOKEN_SCOPES.map((scope) => {
            const checked = scopes.includes(scope);
            const isAdmin = scope === "admin";
            return (
              <label
                key={scope}
                className={`access-key-scope-check${isAdmin ? " access-key-scope-check--full" : ""}${isAdmin && checked ? " is-admin-selected" : ""}`}
              >
                <input type="checkbox" checked={checked} disabled={busy} onChange={(event) => toggleScope(scope, event.target.checked)} />
                <span className="access-key-scope-copy">
                  <span className="access-key-scope-top">
                    <strong>{scopeLabel(scope)}</strong>
                    <span className={`access-key-scope-pill${isAdmin ? " access-key-scope-pill--admin" : ""}`}>{scope}</span>
                  </span>
                  <small>{scopeDescription(scope)}</small>
                </span>
              </label>
            );
          })}
        </div>

        {hasAdmin && (
          <Notice tone="neutral">
            <NoticeTitle>{t("accessKeys.adminWarningTitle")}</NoticeTitle>
            <NoticeDescription>{t("accessKeys.adminWarningDesc")}</NoticeDescription>
          </Notice>
        )}
      </div>

      <div className="access-key-field">
        <div className="access-key-field-label">
          <label htmlFor={expiryId}>{t("accessKeys.expirationLabel")}</label>
          <span className="access-key-hint">{t("accessKeys.optionalLabel")}</span>
        </div>
        <div className="access-key-expiry-row">
          <select
            id={expiryId}
            value={expiryOption}
            disabled={busy}
            onChange={(event) => {
              setExpiryOption(event.target.value as AccessKeyExpiryOption);
              setError("");
            }}
          >
            <option value="never">{t("accessKeys.expiryNever")}</option>
            <option value="7d">{t("accessKeys.expiry7Days")}</option>
            <option value="30d">{t("accessKeys.expiry30Days")}</option>
            <option value="90d">{t("accessKeys.expiry90Days")}</option>
            <option value="1y">{t("accessKeys.expiry1Year")}</option>
            <option value="custom">{t("accessKeys.expiryCustom")}</option>
          </select>
          {expiryOption === "custom" && (
            <input
              id={customDateId}
              type="date"
              aria-label={t("accessKeys.customExpiryDateLabel")}
              value={customDate}
              disabled={busy}
              onChange={(event) => {
                setCustomDate(event.target.value);
                setError("");
              }}
            />
          )}
        </div>
      </div>

      {error && <ErrorNotice>{error}</ErrorNotice>}

      <div className="settings-form-actions">
        <button type="button" className="secondary" disabled={busy} onClick={onCancel}>
          {t("accountSettings.cancel")}
        </button>
        <button type="submit" className="primary" disabled={busy}>
          {busy ? t("accessKeys.creating") : t("accessKeys.createSubmit")}
        </button>
      </div>
    </form>
  );
}
