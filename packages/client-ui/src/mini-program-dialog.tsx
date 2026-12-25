import { useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import { ChevronRight, Download, Grid2x2, Info } from "lucide-react";
import { NativeApiError, type MessageSummary, type MiniProgram } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { ForwardContext } from "./forward-context.ts";
import { t } from "./i18n.ts";
import {
  formatMiniProgramArchive,
  formatMiniProgramVersion,
  miniProgramFilename,
  resolveMiniProgramAppId,
  saveMiniProgramPackage,
} from "./mini-program-helpers.ts";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { readableError } from "./readable-error.ts";
import "./mini-program-dialog.css";

export type MiniProgramSummary = Extract<MessageSummary, { kind: "mini_program" }>;

/**
 * Modal dialog showing live Mini Program metadata and raw `.wxapkg` archive download.
 * Reads the single message first to obtain its top-level `miniProgram.appId` (#1515), then looks
 * up live details when a valid public AppID is present.
 */
export function MiniProgramDialog({
  connection,
  account,
  messageId,
  fallbackName,
  onClose,
  savePackage = saveMiniProgramPackage,
}: {
  connection: Connection;
  account: string;
  messageId: string;
  fallbackName?: string;
  onClose: () => void;
  savePackage?: (bytes: Uint8Array, filename: string) => Promise<boolean> | boolean;
}) {
  const titleId = useId();
  const [info, setInfo] = useState<MiniProgram | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [loadPermissionDenied, setLoadPermissionDenied] = useState(false);
  const [unavailableReason, setUnavailableReason] = useState<"missing_app_id" | "hub_update_required" | null>(null);
  const [staleRelease, setStaleRelease] = useState(false);

  const [downloading, setDownloading] = useState(false);
  const [downloadError, setDownloadError] = useState("");
  const [downloadPermissionDenied, setDownloadPermissionDenied] = useState(false);
  const [statusNotice, setStatusNotice] = useState("");

  const resolvedAppIdRef = useRef<string | null>(null);
  const loadAbortRef = useRef<AbortController | null>(null);
  const downloadAbortRef = useRef<AbortController | null>(null);

  const fetchInfo = useCallback(
    async (options: { afterPackageChanged?: boolean } = {}) => {
      loadAbortRef.current?.abort();
      const controller = new AbortController();
      loadAbortRef.current = controller;
      setLoading(true);
      setLoadError("");
      setLoadPermissionDenied(false);
      setUnavailableReason(null);
      try {
        let appId = resolvedAppIdRef.current;
        if (!appId) {
          const message = await connection.session.client.message(account, messageId);
          if (controller.signal.aborted) return;
          const resolved = resolveMiniProgramAppId(message);
          if (resolved.status !== "found") {
            setUnavailableReason(resolved.status);
            return;
          }
          appId = resolved.appId;
          resolvedAppIdRef.current = appId;
        }
        const result = await connection.session.client.miniProgram(account, appId, controller.signal);
        if (controller.signal.aborted) return;
        setInfo(result);
        setStaleRelease(false);
        setDownloadError("");
        if (options.afterPackageChanged && result.release) {
          setStatusNotice(t("miniProgram.updatedVersion", { version: formatMiniProgramVersion(result.release) }));
        }
      } catch (err) {
        if (controller.signal.aborted) return;
        if (err instanceof NativeApiError && err.status === 403) {
          setLoadPermissionDenied(true);
          setLoadError(t("miniProgram.permissionDeniedRead"));
        } else {
          setLoadError(readableError(err));
        }
      } finally {
        if (!controller.signal.aborted) setLoading(false);
      }
    },
    [account, connection, messageId],
  );

  useEffect(() => {
    downloadAbortRef.current?.abort();
    resolvedAppIdRef.current = null;
    setInfo(null);
    setUnavailableReason(null);
    setStaleRelease(false);
    setDownloading(false);
    setDownloadError("");
    setDownloadPermissionDenied(false);
    setStatusNotice("");
    void fetchInfo();
    return () => {
      loadAbortRef.current?.abort();
      downloadAbortRef.current?.abort();
    };
  }, [fetchInfo]);

  async function downloadArchive() {
    if (!info?.release || downloading || staleRelease) return;
    downloadAbortRef.current?.abort();
    const controller = new AbortController();
    downloadAbortRef.current = controller;
    setDownloading(true);
    setDownloadError("");
    setStatusNotice("");
    const releaseVersion = info.release.version;
    const filename = miniProgramFilename(info.appId, releaseVersion);
    let bytes: Uint8Array;
    try {
      bytes = await connection.session.client.miniProgramPackage(account, info.appId, releaseVersion, controller.signal);
    } catch (err) {
      if (controller.signal.aborted) return;
      if (err instanceof NativeApiError && err.status === 403) {
        setDownloadPermissionDenied(true);
        setDownloadError(t("miniProgram.permissionDeniedMedia"));
      } else if (err instanceof NativeApiError && err.code === "mini_program_package_changed") {
        setStaleRelease(true);
        setDownloadError(readableError(err));
        void fetchInfo({ afterPackageChanged: true });
      } else {
        setDownloadError(readableError(err));
      }
      setDownloading(false);
      return;
    }
    if (controller.signal.aborted) return;
    try {
      const saved = await savePackage(bytes, filename);
      if (!controller.signal.aborted && saved !== false) {
        setStatusNotice(t("miniProgram.savedArchive", { filename }));
      }
    } catch {
      if (!controller.signal.aborted) {
        setDownloadError(t("desktop.fileNotSaved"));
      }
    } finally {
      if (!controller.signal.aborted) setDownloading(false);
    }
  }

  const displayName = info?.name?.trim() || fallbackName?.trim() || t("messageSummary.miniProgram");
  const busy = loading || downloading;

  return (
    <Dialog className="mini-program-dialog" size="sm" labelledBy={titleId} busy={busy} onClose={onClose}>
      <ModalHeader title={t("miniProgram.title")} titleId={titleId} onClose={onClose} closeLabel={t("contactsUi.close")} />

      <div className="mp-warn-banner">
        <Info size={15} aria-hidden="true" />
        <span>{t("miniProgram.desktopNotice")}</span>
      </div>

      {loading && !info ? (
        <div className="mp-status-row" role="status">
          <Spinner size="xs" tone="accent" />
          <span>{t("miniProgram.loading")}</span>
        </div>
      ) : unavailableReason ? (
        <div className="mp-empty-box" role="status">
          <p>{unavailableReason === "hub_update_required" ? t("miniProgram.hubUpdateRequired") : t("miniProgram.missingAppId")}</p>
        </div>
      ) : loadError && !info ? (
        <div className="mp-error-box" role="alert">
          <p>{loadError}</p>
          {!loadPermissionDenied && (
            <button type="button" onClick={() => void fetchInfo()}>
              {t("miniProgram.retry")}
            </button>
          )}
        </div>
      ) : info ? (
        <>
          {loadError && (
            <div className="mp-error-box" role="alert">
              <p>{loadError}</p>
              {!loadPermissionDenied && (
                <button type="button" onClick={() => void fetchInfo({ afterPackageChanged: staleRelease })}>
                  {t("miniProgram.retry")}
                </button>
              )}
            </div>
          )}
          <dl className="mp-kv-grid">
            <dt>{t("miniProgram.fieldName")}</dt>
            <dd className="is-sans">
              <strong>{emojiText(displayName)}</strong>
            </dd>
            <dt>{t("miniProgram.fieldAppId")}</dt>
            <dd>{info.appId}</dd>
            {info.username.trim() && (
              <>
                <dt>{t("miniProgram.fieldUsername")}</dt>
                <dd>{info.username}</dd>
              </>
            )}
            <dt>{t("miniProgram.fieldVersion")}</dt>
            <dd>{info.release ? formatMiniProgramVersion(info.release) : t("miniProgram.noRelease")}</dd>
            {info.description.trim() && (
              <>
                <dt>{t("miniProgram.fieldDescription")}</dt>
                <dd className="is-sans">{emojiText(info.description.trim())}</dd>
              </>
            )}
            {info.release && (
              <>
                <dt>{t("miniProgram.fieldArchive")}</dt>
                <dd>{formatMiniProgramArchive(info.release)}</dd>
              </>
            )}
          </dl>
        </>
      ) : null}

      {downloadError && !loadError && (
        <p className="mp-feedback is-err" role="alert">
          {downloadError}
        </p>
      )}
      {statusNotice && (
        <p className="mp-feedback is-ok" role="status">
          {statusNotice}
        </p>
      )}

      <div className="mp-dialog-foot">
        <button type="button" onClick={onClose}>
          {t("contactsUi.close")}
        </button>
        {info?.release && (
          <button
            type="button"
            className="mp-download-btn"
            disabled={downloading || loading || downloadPermissionDenied || staleRelease}
            onClick={() => void downloadArchive()}
          >
            {downloading ? <Spinner size="xs" tone="current" /> : <Download size={14} aria-hidden="true" />}
            <span>{downloading ? t("miniProgram.downloading") : t("miniProgram.downloadArchive")}</span>
          </button>
        )}
      </div>
    </Dialog>
  );
}

/**
 * Mini Program chat card. Opens the Mini Program info dialog for top-level cards (when a message ID
 * is present), which fetches the single message to read its AppID; stays read-only when selecting
 * or inside embedded previews without a message ID.
 */
export function MiniProgramCard({
  summary,
  connection,
  account,
  messageId,
}: {
  summary: MiniProgramSummary;
  connection?: Connection;
  account?: string;
  messageId?: string;
}) {
  const forward = useContext(ForwardContext);
  const [open, setOpen] = useState(false);

  const appName = summary.appName?.trim();
  const title = summary.title?.trim();
  const interactive = Boolean(messageId && connection && account) && !forward?.selecting;
  const displayLabel = title || appName || t("messageSummary.miniProgram");

  const content = (
    <>
      <div className="summary-card-stack">
        {appName && title && (
          <div className="summary-card-head">
            <Grid2x2 size={13} aria-hidden="true" />
            <span>{emojiText(appName)}</span>
          </div>
        )}
        <span className="summary-card-title">{emojiText(displayLabel)}</span>
        {summary.description?.trim() && <span className="summary-card-sub">{emojiText(summary.description.trim())}</span>}
      </div>
      <div className="summary-card-foot">
        <span>{summary.isProfileCard ? t("messageSummary.miniProgramCard") : t("messageSummary.miniProgram")}</span>
        <span className="summary-card-foot-end">
          <span>{interactive ? t("miniProgram.inspect") : t("messageSummary.statusReadOnly")}</span>
          {interactive && <ChevronRight size={13} className="summary-card-chevron" aria-hidden="true" />}
        </span>
      </div>
    </>
  );

  if (!interactive || !messageId || !connection || !account) {
    return <div className="bubble summary-card summary-miniprogram">{content}</div>;
  }

  return (
    <>
      <button
        type="button"
        className="bubble summary-card summary-miniprogram is-interactive"
        aria-haspopup="dialog"
        aria-label={t("miniProgram.cardAction", { name: displayLabel })}
        onClick={() => setOpen(true)}
      >
        {content}
      </button>
      {open && (
        <MiniProgramDialog connection={connection} account={account} messageId={messageId} fallbackName={appName || title} onClose={() => setOpen(false)} />
      )}
    </>
  );
}
