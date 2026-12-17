import type { NativeIssuedAccessToken } from "@agent-wechat/shared";
import { useEffect, useRef, useState } from "react";
import { buildCliSnippet, buildCurlSnippet, describeTokenAccounts, formatTokenDate, maskTokenSecret, tokenFileName } from "./access-keys.ts";
import { copyDesktopToken, desktop, saveDesktopTokenFile } from "./desktop.ts";
import { richText, t } from "./i18n.ts";
import { desktopErrorMessage } from "./settings-desktop-store.ts";
import type { Account } from "./session.ts";
import { ErrorNotice, Icon, NoticeDescription, NoticeTitle } from "./ui.tsx";

async function copyText(text: string, isSecret: boolean): Promise<void> {
  if (desktop && isSecret) {
    try {
      await copyDesktopToken(text);
      return;
    } catch {
      // Fall back to navigator.clipboard when running under a mock desktop bridge.
    }
  }
  if (!navigator.clipboard?.writeText) {
    throw new Error(t("accessKeys.copyFailed"));
  }
  await navigator.clipboard.writeText(text);
}

function downloadWebTokenFile(secret: string, filename: string): void {
  const blob = new Blob([`${secret}\n`], { type: "text/plain;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  try {
    const link = document.createElement("a");
    link.href = url;
    link.download = filename;
    document.body.appendChild(link);
    link.click();
    link.remove();
  } finally {
    URL.revokeObjectURL(url);
  }
}

/** One-time reveal panel for a newly minted scoped access key. */
export function AccessKeyRevealCard({
  issued,
  endpoint,
  accounts,
  externalDismissPrompt = false,
  onSavedStateChange,
  onCancelDismissPrompt,
  onDone,
  onStatus,
}: {
  issued: NativeIssuedAccessToken;
  endpoint: string;
  accounts: readonly Account[];
  externalDismissPrompt?: boolean;
  onSavedStateChange?: (saved: boolean) => void;
  onCancelDismissPrompt?: () => void;
  onDone: () => void;
  onStatus: (message: string) => void;
}) {
  const [revealed, setRevealed] = useState(false);
  const [copied, setCopied] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [snippetTab, setSnippetTab] = useState<"cli" | "curl">("cli");
  const [confirmDismiss, setConfirmDismiss] = useState(false);
  const [actionError, setActionError] = useState("");
  const confirmBoxRef = useRef<HTMLDivElement | null>(null);

  const isSavedOrCopied = copied || saved;
  const showingConfirm = confirmDismiss || (externalDismissPrompt && !isSavedOrCopied);

  useEffect(() => {
    onSavedStateChange?.(isSavedOrCopied);
  }, [isSavedOrCopied, onSavedStateChange]);

  useEffect(() => {
    if (showingConfirm) {
      confirmBoxRef.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [showingConfirm]);

  const filename = tokenFileName(issued.grant.name);
  const masked = maskTokenSecret(issued.token, issued.grant.tokenPrefix);
  const cliSnippet = buildCliSnippet(endpoint, issued.grant.name, issued.grant.accounts, issued.grant.scopes, accounts);
  const curlSnippet = buildCurlSnippet(endpoint, issued.grant.name, issued.grant.accounts, issued.grant.scopes, accounts);
  const activeSnippet = snippetTab === "cli" ? cliSnippet : curlSnippet;

  async function handleCopySecret() {
    setActionError("");
    try {
      await copyText(issued.token, true);
      setCopied(true);
      setConfirmDismiss(false);
      onCancelDismissPrompt?.();
      onStatus(t("accessKeys.copiedKeyNotice"));
    } catch (err) {
      setActionError(desktopErrorMessage(err));
    }
  }

  async function handleSaveFile() {
    setActionError("");
    setSaving(true);
    try {
      if (desktop) {
        const wrote = await saveDesktopTokenFile(issued.token, filename);
        if (wrote) {
          setSaved(true);
          setConfirmDismiss(false);
          onCancelDismissPrompt?.();
          onStatus(t("accessKeys.savedProtectedFileNotice", { file: filename }));
        }
      } else {
        downloadWebTokenFile(issued.token, filename);
        setSaved(true);
        setConfirmDismiss(false);
        onCancelDismissPrompt?.();
        onStatus(t("accessKeys.downloadedFileNotice", { file: filename }));
      }
    } catch (err) {
      setActionError(desktopErrorMessage(err));
    } finally {
      setSaving(false);
    }
  }

  async function handleCopySnippet() {
    setActionError("");
    try {
      await copyText(activeSnippet, false);
      onStatus(snippetTab === "cli" ? t("accessKeys.copiedCliSnippet") : t("accessKeys.copiedCurlSnippet"));
    } catch (err) {
      setActionError(desktopErrorMessage(err));
    }
  }

  function handleDoneClick() {
    if (!copied && !saved) {
      setConfirmDismiss(true);
      return;
    }
    onDone();
  }

  return (
    <div className="access-key-reveal-card">
      <div className="notice access-key-reveal-notice" role="status">
        <Icon name="alert" />
        <NoticeTitle>{t("accessKeys.revealWarningTitle", { name: issued.grant.name })}</NoticeTitle>
        <NoticeDescription>{t("accessKeys.revealWarningDesc")}</NoticeDescription>
      </div>

      <div className="access-key-grants-line">
        <span>{describeTokenAccounts(issued.grant.accounts, accounts)}</span>
        <span className="access-key-dot" aria-hidden="true">
          ·
        </span>
        {issued.grant.scopes.map((scope) => (
          <span key={scope} className={`access-key-scope-pill${scope === "admin" ? " access-key-scope-pill--admin" : ""}`}>
            {scope}
          </span>
        ))}
        <span className="access-key-dot" aria-hidden="true">
          ·
        </span>
        <span>{issued.grant.expiresAt ? t("accessKeys.expiresOn", { date: formatTokenDate(issued.grant.expiresAt) }) : t("accessKeys.neverExpires")}</span>
      </div>

      <div className="access-key-secret-box">
        <div className="access-key-secret-input-row">
          <input readOnly value={revealed ? issued.token : masked} aria-label={t("accessKeys.newSecretInputLabel")} />
          <button type="button" className="secondary" onClick={() => setRevealed((open) => !open)}>
            <Icon name={revealed ? "eye-off" : "eye"} />
            <span>{revealed ? t("main.hide") : t("main.show")}</span>
          </button>
        </div>

        <div className="access-key-secret-actions">
          <button type="button" className="primary" onClick={() => void handleCopySecret()}>
            <Icon name={copied ? "check" : "copy"} />
            <span>{copied ? t("desktopUi.copied") : t("accessKeys.copyKey")}</span>
          </button>
          <button type="button" className="secondary" disabled={saving} onClick={() => void handleSaveFile()}>
            <Icon name={saved ? "check" : "download"} />
            <span>
              {desktop
                ? saved
                  ? t("accessKeys.savedProtectedFile")
                  : t("accessKeys.saveProtectedFile")
                : saved
                  ? t("accessKeys.downloadedFile")
                  : t("accessKeys.downloadFile")}
            </span>
          </button>
        </div>

        <span className="access-key-hint">
          {desktop
            ? richText("accessKeys.desktopFileHint", {
                command: <code>wx --token-file</code>,
              })
            : richText("accessKeys.webFileHint", {
                command: <code>{`chmod 600 ${filename}`}</code>,
              })}
        </span>
      </div>

      <div className="access-key-snippet-box">
        <div className="access-key-snippet-head">
          <fieldset className="access-key-snippet-tabs" aria-label={t("accessKeys.snippetFormatLabel")}>
            <button
              type="button"
              className={`access-key-snippet-tab${snippetTab === "cli" ? " is-active" : ""}`}
              aria-pressed={snippetTab === "cli"}
              onClick={() => setSnippetTab("cli")}
            >
              {t("accessKeys.snippetCliTab")}
            </button>
            <button
              type="button"
              className={`access-key-snippet-tab${snippetTab === "curl" ? " is-active" : ""}`}
              aria-pressed={snippetTab === "curl"}
              onClick={() => setSnippetTab("curl")}
            >
              {t("accessKeys.snippetCurlTab")}
            </button>
          </fieldset>
          <button type="button" className="text-button" onClick={() => void handleCopySnippet()}>
            <Icon name="copy" />
            <span>{t("accessKeys.copySnippet")}</span>
          </button>
        </div>
        <pre className="access-key-snippet-code">{activeSnippet}</pre>
      </div>

      {actionError && <ErrorNotice>{actionError}</ErrorNotice>}

      {showingConfirm ? (
        <div ref={confirmBoxRef} className="access-key-confirm-box" role="alert">
          <strong>{t("accessKeys.unsavedDismissTitle")}</strong>
          <p>{t("accessKeys.unsavedDismissDesc")}</p>
          <div className="access-key-confirm-actions">
            <button
              type="button"
              className="secondary"
              onClick={() => {
                setConfirmDismiss(false);
                onCancelDismissPrompt?.();
              }}
            >
              {t("accessKeys.keepOpen")}
            </button>
            <button type="button" className="danger" onClick={onDone}>
              {t("accessKeys.closeAnyway")}
            </button>
          </div>
        </div>
      ) : (
        <div className="settings-form-actions">
          <button type="button" className="secondary" onClick={handleDoneClick}>
            {t("accessKeys.done")}
          </button>
        </div>
      )}
    </div>
  );
}
