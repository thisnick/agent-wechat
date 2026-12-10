import { useCallback, useEffect, useRef, useState } from "react";
import type { Connection } from "./connection.ts";
import { formatGroupQrExpiry, groupQrFilename, readableGroupQrError } from "./group-extras-helpers.ts";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import { Icon } from "./ui.tsx";
import "./contact-requests.css";
import "./group-settings.css";

type QrPayload = {
  objectUrl: string;
  contentType: string;
  url: string | null;
  fetchedAtMs: number;
};

/**
 * Fetches and displays a joined group's live invite QR code on demand without
 * writing it to browser or disk caches.
 */
export function GroupQrDialog({
  connection,
  account,
  groupId,
  groupName,
  close,
}: {
  connection: Connection;
  account: string;
  groupId: string;
  groupName: string;
  close: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const abortRef = useRef<AbortController | null>(null);
  const objectUrlRef = useRef<string | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);
  const requestIdRef = useRef(0);
  const [loading, setLoading] = useState(true);
  const [qr, setQr] = useState<QrPayload | null>(null);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState("");

  const revokeObjectUrl = useCallback(() => {
    if (objectUrlRef.current) {
      URL.revokeObjectURL(objectUrlRef.current);
      objectUrlRef.current = null;
    }
  }, []);

  const loadQr = useCallback(async () => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    const requestId = ++requestIdRef.current;
    setLoading(true);
    setError("");
    setCopyError("");
    setCopied(false);
    try {
      const reply = await connection.session.client.groupQrCode(account, groupId, controller.signal);
      if (controller.signal.aborted || requestId !== requestIdRef.current) return;
      const bytes = new Uint8Array(reply.bytes);
      const nextObjectUrl = URL.createObjectURL(new Blob([bytes], { type: reply.contentType }));
      revokeObjectUrl();
      objectUrlRef.current = nextObjectUrl;
      setQr({
        objectUrl: nextObjectUrl,
        contentType: reply.contentType,
        url: reply.url && reply.url.length > 0 ? reply.url : null,
        fetchedAtMs: Date.now(),
      });
    } catch (cause) {
      if (controller.signal.aborted || requestId !== requestIdRef.current) return;
      revokeObjectUrl();
      setQr(null);
      setError(readableGroupQrError(cause));
    } finally {
      if (!controller.signal.aborted && requestId === requestIdRef.current) {
        setLoading(false);
      }
    }
  }, [account, connection.session.client, groupId, revokeObjectUrl]);

  useEffect(() => {
    mountedRef.current = true;
    const dialog = dialogRef.current;
    if (!dialog) return;
    dialog.showModal();
    closeRef.current?.focus();
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      revokeObjectUrl();
      if (dialog.open) dialog.close();
    };
  }, [revokeObjectUrl]);

  useEffect(() => {
    void loadQr();
  }, [loadQr]);

  function saveImage() {
    if (!qr) return;
    const link = document.createElement("a");
    link.href = qr.objectUrl;
    link.download = groupQrFilename(groupName, qr.contentType);
    link.style.display = "none";
    (dialogRef.current ?? document.body).append(link);
    link.click();
    link.remove();
  }

  function copyInviteLink() {
    if (!qr?.url) return;
    setCopyError("");
    if (!navigator.clipboard?.writeText) {
      setCopyError(t("groupSettings.qrCopyFailed"));
      return;
    }
    void navigator.clipboard
      .writeText(qr.url)
      .then(() => {
        if (!mountedRef.current) return;
        setCopied(true);
        if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
        copyTimerRef.current = setTimeout(() => setCopied(false), 2200);
      })
      .catch(() => {
        if (!mountedRef.current) return;
        setCopyError(t("groupSettings.qrCopyFailed"));
      });
  }

  const isPng = !qr || qr.contentType.startsWith("image/png");

  return (
    <dialog
      ref={dialogRef}
      className="contact-request-dialog group-qr-dialog"
      aria-label={t("groupSettings.groupQrCode")}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      onClose={close}
    >
      <div className="contact-request-heading group-qr-heading">
        <h2>{t("groupSettings.groupQrCode")}</h2>
        <div className="group-qr-heading-actions">
          <InfoPopover label={t("groupSettings.qrExpiryInfoLabel")} title={t("groupSettings.qrExpiryInfoTitle")} align="end" side="top">
            {t("groupSettings.qrExpiryInfoBody")}
          </InfoPopover>
          <button ref={closeRef} type="button" className="icon-btn" aria-label={t("groupSettings.closeGroupQr")} onClick={close}>
            <Icon name="close" />
          </button>
        </div>
      </div>

      <div className="group-qr-content" aria-busy={loading}>
        {loading && !qr && (
          <div className="group-qr-loading" role="status" aria-live="polite">
            <span className="group-qr-spinner" aria-hidden="true" />
            <span>{t("groupSettings.loadingGroupQr")}</span>
          </div>
        )}

        {qr && (
          <div className="group-qr-card">
            <div className="group-qr-frame">
              <img className="group-qr-image" src={qr.objectUrl} alt={t("groupSettings.groupQrAlt", { name: groupName })} />
            </div>
            <div className="group-qr-meta">
              <h3 className="group-qr-name">{groupName}</h3>
              <p className="group-qr-expiry">{t("groupSettings.qrValidUntil", { date: formatGroupQrExpiry(qr.fetchedAtMs) })}</p>
              <div className="group-qr-actions">
                <button type="button" className="group-qr-action" disabled={loading} onClick={saveImage}>
                  <Icon name="download" />
                  <span>{isPng ? t("groupSettings.saveQrPng") : t("groupSettings.saveQrImage")}</span>
                </button>
                {qr.url && (
                  <button type="button" className="group-qr-action" disabled={loading} onClick={copyInviteLink}>
                    <Icon name={copied ? "check" : "copy"} />
                    <span>{copied ? t("groupSettings.copied") : t("groupSettings.copyInviteLink")}</span>
                  </button>
                )}
                <button type="button" className="group-qr-action" disabled={loading} onClick={() => void loadQr()}>
                  <Icon name="refresh" />
                  <span>{loading ? t("groupSettings.refreshing") : t("groupSettings.refreshQr")}</span>
                </button>
              </div>
              {copyError && (
                <p className="group-qr-inline-error" role="alert">
                  {copyError}
                </p>
              )}
            </div>
          </div>
        )}

        {error && (
          <div className="group-qr-error-wrap">
            <div className="group-qr-error-banner" role="alert">
              <Icon name="alert" />
              <span>{error}</span>
            </div>
            <div className="group-qr-error-actions">
              <button type="button" className="group-qr-action" disabled={loading} onClick={() => void loadQr()}>
                <Icon name="refresh" />
                <span>{t("groupSettings.tryAgain")}</span>
              </button>
            </div>
          </div>
        )}
      </div>
    </dialog>
  );
}
