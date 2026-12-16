import type { OwnQrCodeStyle } from "@agent-wechat/shared";
import { AlertCircle, Check, Copy, Download, RotateCcw } from "lucide-react";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { Dialog } from "../primitives/dialog.tsx";
import { ModalHeader } from "../primitives/modal-header.tsx";
import { Spinner } from "../primitives/spinner.tsx";
import { ownQrFilename, readableProfileError } from "./profile-helpers.ts";
import "./own-qr-dialog.css";

type QrData = {
  objectUrl: string;
  contentType: string;
  url: string | null;
  footer: string | null;
};

/**
 * Fetches and displays the logged-in account's live personal QR code on demand
 * without caching it on disk, with style switching, copy/save, and confirmed reset.
 */
export function OwnQrDialog({
  connection,
  accountId,
  displayName,
  onClose,
}: {
  connection: Connection;
  accountId: string;
  displayName: string;
  onClose: () => void;
}) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const abortRef = useRef<AbortController | null>(null);
  const urlRef = useRef<string | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const requestIdRef = useRef(0);

  const [style, setStyle] = useState<OwnQrCodeStyle>("classic");
  const [qr, setQr] = useState<QrData | null>(null);
  const [loading, setLoading] = useState(true);
  const [resetting, setResetting] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");

  const revokeUrl = useCallback(() => {
    if (urlRef.current) {
      URL.revokeObjectURL(urlRef.current);
      urlRef.current = null;
    }
  }, []);

  const fetchQr = useCallback(
    async (nextStyle: OwnQrCodeStyle, reset: boolean) => {
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      const reqId = ++requestIdRef.current;
      if (reset) setResetting(true);
      else setLoading(true);
      setError("");
      setCopied(false);
      try {
        const reply = reset
          ? await connection.session.client.resetOwnQrCode(accountId, { style: nextStyle, signal: controller.signal })
          : await connection.session.client.ownQrCode(accountId, { style: nextStyle, signal: controller.signal });
        if (controller.signal.aborted || reqId !== requestIdRef.current) return;
        const nextUrl = URL.createObjectURL(new Blob([new Uint8Array(reply.bytes)], { type: reply.contentType }));
        revokeUrl();
        urlRef.current = nextUrl;
        setQr({
          objectUrl: nextUrl,
          contentType: reply.contentType,
          url: reply.url || null,
          footer: reply.footer || null,
        });
        setConfirmReset(false);
      } catch (cause) {
        if (controller.signal.aborted || reqId !== requestIdRef.current) return;
        setError(readableProfileError(cause));
      } finally {
        if (!controller.signal.aborted && reqId === requestIdRef.current) {
          setLoading(false);
          setResetting(false);
        }
      }
    },
    [accountId, connection.session.client, revokeUrl],
  );

  useEffect(() => {
    void fetchQr(style, false);
  }, [fetchQr, style]);

  useEffect(
    () => () => {
      abortRef.current?.abort();
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      revokeUrl();
    },
    [revokeUrl],
  );

  function saveImage() {
    if (!qr) return;
    const link = document.createElement("a");
    link.href = qr.objectUrl;
    link.download = ownQrFilename(displayName, qr.contentType);
    link.style.display = "none";
    (dialogRef.current ?? document.body).append(link);
    link.click();
    link.remove();
  }

  function copyLink() {
    if (!qr?.url || !navigator.clipboard?.writeText) return;
    void navigator.clipboard
      .writeText(qr.url)
      .then(() => {
        setCopied(true);
        if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
        copyTimerRef.current = setTimeout(() => setCopied(false), 2200);
      })
      .catch(() => setError(t("me.copyFailed")));
  }

  const busy = loading || resetting;

  return (
    <Dialog ref={dialogRef} className="own-qr-dialog" size="md" labelledBy={titleId} busy={busy} initialFocusRef={closeRef} onClose={onClose}>
      <ModalHeader title={t("me.myQrCode")} titleId={titleId} onClose={onClose} closeLabel={t("me.closeDialog")} closeButtonRef={closeRef} />

      <div className="own-qr-body" aria-busy={busy}>
        <fieldset className="own-qr-styles" aria-label={t("me.qrStyleLabel")}>
          <button
            type="button"
            className={`own-qr-style-btn${style === "classic" ? " is-active" : ""}`}
            aria-pressed={style === "classic"}
            disabled={busy}
            onClick={() => setStyle("classic")}
          >
            {t("me.qrStyleClassic")}
          </button>
          <button
            type="button"
            className={`own-qr-style-btn${style === "colorful" ? " is-active" : ""}`}
            aria-pressed={style === "colorful"}
            disabled={busy}
            onClick={() => setStyle("colorful")}
          >
            {t("me.qrStyleColorful")}
          </button>
        </fieldset>

        {loading && !qr && (
          <div className="own-qr-loading" role="status" aria-live="polite">
            <Spinner size="md" tone="accent" />
            <span>{t("me.loadingQr")}</span>
          </div>
        )}

        {qr && (
          <>
            <div className="own-qr-frame">
              <img className="own-qr-img" src={qr.objectUrl} alt={t("me.qrImageAlt", { name: displayName })} />
            </div>
            <p className="own-qr-caption">{qr.footer || t("me.qrCaption", { name: displayName })}</p>
            <div className="own-qr-actions">
              <button type="button" className="own-qr-action" disabled={busy} onClick={saveImage}>
                <Download size={15} strokeWidth={1.8} aria-hidden="true" />
                <span>{t("me.saveQr")}</span>
              </button>
              {qr.url && (
                <button type="button" className="own-qr-action" disabled={busy} onClick={copyLink}>
                  {copied ? <Check size={15} strokeWidth={1.9} aria-hidden="true" /> : <Copy size={15} strokeWidth={1.8} aria-hidden="true" />}
                  <span>{copied ? t("me.copied") : t("me.copyLink")}</span>
                </button>
              )}
              {!confirmReset && (
                <button type="button" className="own-qr-action" disabled={busy} onClick={() => setConfirmReset(true)}>
                  <RotateCcw size={15} strokeWidth={1.8} aria-hidden="true" />
                  <span>{t("me.resetQr")}</span>
                </button>
              )}
            </div>
          </>
        )}

        {confirmReset && (
          <div className="own-qr-reset-confirm" role="alert">
            <p>{t("me.resetQrWarning")}</p>
            <div className="own-qr-reset-btns">
              <button type="button" className="own-qr-action" disabled={resetting} onClick={() => setConfirmReset(false)}>
                {t("me.cancel")}
              </button>
              <button type="button" className="own-qr-action is-danger" disabled={resetting} onClick={() => void fetchQr(style, true)}>
                {resetting ? <Spinner size="sm" /> : <RotateCcw size={14} strokeWidth={1.8} aria-hidden="true" />}
                <span>{resetting ? t("me.resettingQr") : t("me.confirmResetQr")}</span>
              </button>
            </div>
          </div>
        )}

        {error && (
          <div className="own-qr-error" role="alert">
            <AlertCircle size={15} strokeWidth={1.8} aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}
      </div>
    </Dialog>
  );
}
