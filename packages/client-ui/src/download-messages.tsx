import { useEffect, useMemo, useRef, useState } from "react";
import type {
  DownloadQuality,
  MessageDownload,
  MessageDownloadItem,
  MessageDownloadPreview,
  NativeMessage,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { desktop, saveDesktopDownload } from "./desktop.ts";
import {
  formatBytes,
  formatDownloadItemState,
  formatDownloadKind,
  formatDownloadSizeEstimate,
  formatDownloadSkipReason,
  formatDownloadVariant,
  formatFallbackReason,
  formatOriginalUpgradeNote,
  saveWebDownloadStream,
  waitDownloadBundle,
} from "./download-helpers.ts";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";
import { Icon } from "./ui.tsx";
import "./download-messages.css";

type Phase = "preview" | "preparing" | "saving" | "ready";

function pillClass(item: MessageDownloadItem): string {
  switch (item.state) {
    case "ready":
      return "download-pill is-ready";
    case "fallback_ready":
    case "skipped":
    case "failed":
      return "download-pill is-warn";
    default:
      return "download-pill is-muted";
  }
}

function itemDetail(item: MessageDownloadItem): string {
  if (item.state === "skipped" || item.state === "failed") {
    return formatDownloadSkipReason(item.reason);
  }
  if (item.fallbackReason) {
    const resolved = formatDownloadVariant(item.resolvedVariant);
    const reason = formatFallbackReason(item.fallbackReason);
    return resolved ? `${resolved} · ${reason}` : reason;
  }
  return formatDownloadVariant(item.resolvedVariant ?? item.requestedVariant);
}

function itemSizeText(item: MessageDownloadItem): string {
  if (item.state === "skipped" || item.state === "failed" || item.state === "cancelled") {
    return "";
  }
  const bytes = item.actualBytes ?? item.estimatedBytes;
  if (bytes !== null) return formatBytes(bytes);
  return item.sizeKnown ? "" : t("download.sizeUnknown");
}

function DownloadItemsList({ items }: { items: MessageDownloadItem[] }) {
  return (
    <div className="download-list-wrap">
      <div className="download-list-heading">
        {t("download.itemsHeading", { count: items.length })}
      </div>
      <ul className="download-file-list">
        {items.map((item) => {
          const sizeText = itemSizeText(item);
          return (
            <li key={item.messageId} className="download-file-row">
              <div className="download-file-main">
                <span className="download-file-name">
                  {item.archivePath ?? formatDownloadKind(item.kind)}
                </span>
                <span className="download-file-detail">{itemDetail(item)}</span>
              </div>
              <div className="download-file-meta">
                {sizeText && <span className="download-file-size">{sizeText}</span>}
                <span className={pillClass(item)}>
                  {formatDownloadItemState(item.state)}
                </span>
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function DownloadProgressCard({
  phase,
  bundle,
}: {
  phase: Phase;
  bundle: MessageDownload;
}) {
  const knownTotal = bundle.totalBytes;
  const pct =
    knownTotal && knownTotal > 0
      ? Math.min(100, Math.round((bundle.completedBytes / knownTotal) * 100))
      : null;
  const heading =
    phase === "saving"
      ? t("download.savingHeading")
      : t("download.preparingHeading");
  const counter =
    knownTotal !== null
      ? t("download.progressBytes", {
          completed: formatBytes(bundle.completedBytes),
          total: formatBytes(knownTotal),
        })
      : t("download.progressUnknownTotal", {
          completed: formatBytes(bundle.completedBytes),
        });
  return (
    <div className="download-progress-card" role="status" aria-live="polite">
      <div className="download-progress-head">
        <span>{heading}</span>
        <span>{pct !== null ? `${pct}%` : ""}</span>
      </div>
      <div className="download-progress-track">
        <div
          className={`download-progress-fill${pct === null ? " is-indeterminate" : ""}`}
          style={pct !== null ? { width: `${pct}%` } : undefined}
        />
      </div>
      <span className="download-stat-sub">{counter}</span>
    </div>
  );
}

export function DownloadMessagesDialog({
  connection,
  account,
  sourceThreadId,
  messages,
  close,
  completed,
}: {
  connection: Connection;
  account: string;
  sourceThreadId: string;
  messages: NativeMessage[];
  close: () => void;
  completed: (bundle: MessageDownload) => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const messageIds = useMemo(() => messages.map((m) => m.id), [messages]);
  const [quality, setQuality] = useState<DownloadQuality>("original");
  const [phase, setPhase] = useState<Phase>("preview");
  const [preview, setPreview] = useState<MessageDownloadPreview | null>(null);
  const [loadingPreview, setLoadingPreview] = useState(true);
  const [bundle, setBundle] = useState<MessageDownload | null>(null);
  const [error, setError] = useState("");
  const activeBundleId = useRef<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);

  function releaseActiveBundle() {
    const id = activeBundleId.current;
    activeBundleId.current = null;
    if (id) {
      void connection.session.client
        .cancelMessageDownload(account, id)
        .catch(() => {});
    }
  }

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog && !dialog.open) dialog.showModal();
    return () => {
      abortRef.current?.abort();
      const id = activeBundleId.current;
      activeBundleId.current = null;
      if (id) {
        void connection.session.client
          .cancelMessageDownload(account, id)
          .catch(() => {});
      }
      if (dialog?.open) dialog.close();
    };
  }, [account, connection]);

  useEffect(() => {
    const controller = new AbortController();
    setLoadingPreview(true);
    setError("");
    void connection.session.client
      .previewMessageDownload(
        account,
        { messageIds, sourceThreadId, quality },
        controller.signal,
      )
      .then((next) => {
        if (!controller.signal.aborted) {
          setPreview(next);
          setLoadingPreview(false);
        }
      })
      .catch((err) => {
        if (controller.signal.aborted) return;
        setError(readableError(err));
        setLoadingPreview(false);
      });
    return () => controller.abort();
  }, [account, connection, messageIds, quality, sourceThreadId]);

  async function saveReadyBundle(ready: MessageDownload, signal: AbortSignal) {
    setPhase("saving");
    setError("");
    try {
      const saved =
        desktop && connection.desktopId
          ? await saveDesktopDownload(
              connection.desktopId,
              account,
              ready.id,
              ready.suggestedFilename,
            )
          : await saveWebDownloadStream(
              connection.session.client,
              account,
              ready,
              signal,
            );
      if (signal.aborted) return;
      if (!saved) {
        setPhase("ready");
        return;
      }
      releaseActiveBundle();
      completed(ready);
      close();
    } catch (err) {
      if (signal.aborted) return;
      setPhase("ready");
      setError(
        err instanceof Error && err.message
          ? err.message
          : t("download.saveFailed"),
      );
    }
  }

  async function startDownload() {
    if (phase === "ready" && bundle) {
      const controller = new AbortController();
      abortRef.current = controller;
      await saveReadyBundle(bundle, controller.signal);
      return;
    }
    const controller = new AbortController();
    abortRef.current = controller;
    setPhase("preparing");
    setError("");
    try {
      const created = await connection.session.client.createMessageDownload(
        account,
        { messageIds, sourceThreadId, quality },
        controller.signal,
      );
      if (controller.signal.aborted) {
        void connection.session.client
          .cancelMessageDownload(account, created.id)
          .catch(() => {});
        return;
      }
      activeBundleId.current = created.id;
      setBundle(created);
      const settled =
        created.state === "preparing"
          ? await waitDownloadBundle(connection.session.client, account, created, {
              signal: controller.signal,
              onUpdate: (next) => setBundle(next),
            })
          : created;
      if (controller.signal.aborted) return;
      if (settled.state !== "ready") {
        releaseActiveBundle();
        setBundle(null);
        setPhase("preview");
        setError(
          settled.reason === "no_downloadable_items"
            ? t("download.nothingDownloadable")
            : t("download.failed"),
        );
        return;
      }
      setBundle(settled);
      await saveReadyBundle(settled, controller.signal);
    } catch (err) {
      if (controller.signal.aborted) return;
      releaseActiveBundle();
      setBundle(null);
      setPhase("preview");
      setError(readableError(err));
    }
  }

  function cancelAndClose() {
    abortRef.current?.abort();
    releaseActiveBundle();
    close();
  }

  const single = messages.length === 1;
  const activeSummary = bundle?.summary ?? preview?.summary ?? null;
  const activeItems = bundle?.items ?? preview?.items ?? [];
  const packaging = bundle?.packaging ?? preview?.packaging ?? (single ? "single_file" : "zip");
  const canStart =
    !loadingPreview &&
    (phase === "ready" ||
      (phase === "preview" && !!preview && preview.summary.includedItems > 0));
  const primaryLabel =
    phase === "ready"
      ? t("download.saveAgain")
      : packaging === "single_file"
        ? t("download.startSingle")
        : t("download.startZip");

  return (
    <dialog
      ref={dialogRef}
      className="contact-request-dialog download-dialog"
      aria-label={single ? t("download.dialogTitleSingle") : t("download.dialogTitle")}
      onCancel={(event) => {
        event.preventDefault();
        cancelAndClose();
      }}
    >
      <div className="contact-request-heading">
        <h2>
          {single ? t("download.dialogTitleSingle") : t("download.dialogTitle")}
        </h2>
        <button
          type="button"
          aria-label={t("contactsUi.close")}
          onClick={cancelAndClose}
        >
          <Icon name="close" />
        </button>
      </div>

      {loadingPreview && !preview && (
        <p className="download-stat-sub">{t("download.loadingPreview")}</p>
      )}

      {activeSummary && (
        <div className="download-summary-grid">
          <div className="download-stat-card">
            <span className="download-stat-label">
              {packaging === "single_file"
                ? t("download.packagingSingle")
                : t("download.packagingZip")}
            </span>
            <span
              className="download-stat-value"
              title={bundle?.suggestedFilename ?? preview?.suggestedFilename}
            >
              {bundle?.suggestedFilename ?? preview?.suggestedFilename}
            </span>
            {packaging === "zip" && (
              <span className="download-stat-sub">
                {preview?.includesTextFile
                  ? t("download.zipContentsWithText")
                  : t("download.zipContentsNote")}
              </span>
            )}
          </div>
          <div className="download-stat-card">
            <span className="download-stat-label">{t("download.estimatedSize")}</span>
            <span className="download-stat-value">
              {bundle?.contentBytes != null
                ? formatBytes(bundle.contentBytes)
                : formatDownloadSizeEstimate(activeSummary)}
            </span>
          </div>
          <div className="download-stat-card">
            <span className="download-stat-label">{t("download.sourcesLabel")}</span>
            <span className="download-stat-value">
              {activeSummary.fetchCount === 0
                ? t("download.allCached")
                : t("download.fetchCount", { count: activeSummary.fetchCount })}
            </span>
          </div>
        </div>
      )}

      {preview && phase === "preview" && (
        <label
          className={`download-quality-card${loadingPreview ? " is-disabled" : ""}`}
        >
          <div className="download-quality-copy">
            <span className="download-quality-title">
              {t("download.originalsTitle")}
            </span>
            <span className="download-quality-meta">
              {t("download.originalsFallbackNote")}
            </span>
            <span className="download-quality-delta">
              {formatOriginalUpgradeNote(preview.originalUpgrade)}
            </span>
          </div>
          <input
            type="checkbox"
            className="download-quality-toggle"
            checked={quality === "original"}
            disabled={loadingPreview}
            onChange={(event) =>
              setQuality(event.target.checked ? "original" : "standard")
            }
          />
        </label>
      )}

      {(phase === "preparing" || phase === "saving") && bundle && (
        <DownloadProgressCard phase={phase} bundle={bundle} />
      )}

      {activeSummary &&
        (activeSummary.fallbackItems > 0 ||
          activeSummary.skippedItems > 0 ||
          activeSummary.unknownSizeCount > 0) && (
          <div className="download-notices">
            {activeSummary.fallbackItems > 0 && (
              <div className="download-notice is-warn">
                <Icon name="info" />
                <span>
                  {t("download.fallbackNotice", {
                    count: activeSummary.fallbackItems,
                  })}
                </span>
              </div>
            )}
            {activeSummary.skippedItems > 0 && (
              <div className="download-notice is-warn">
                <Icon name="alert" />
                <span>
                  {t("download.skippedNotice", {
                    count: activeSummary.skippedItems,
                  })}
                </span>
              </div>
            )}
            {activeSummary.unknownSizeCount > 0 && (
              <div className="download-notice">
                <Icon name="info" />
                <span>{t("download.unknownSizeNotice")}</span>
              </div>
            )}
          </div>
        )}

      {activeItems.length > 0 && <DownloadItemsList items={activeItems} />}

      {preview && preview.summary.includedItems === 0 && !error && (
        <p className="download-error" role="alert">
          {t("download.nothingDownloadable")}
        </p>
      )}

      {error && (
        <p className="download-error" role="alert">
          {error}
        </p>
      )}

      <div className="download-footer">
        <button type="button" onClick={cancelAndClose}>
          {t("contactsUi.cancel")}
        </button>
        <button
          type="button"
          className="download-primary-btn"
          disabled={!canStart}
          onClick={() => void startDownload()}
        >
          <Icon name="download" />
          {primaryLabel}
        </button>
      </div>
    </dialog>
  );
}
