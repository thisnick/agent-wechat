import { RotateCw } from "lucide-react";
import { useId, type ReactNode } from "react";
import { t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { Icon } from "./ui.tsx";

export type MediaDownloadButtonState = "ready" | "pending" | "downloading" | "saving" | "unavailable" | "failed";

export type MediaDownloadButtonProps = {
  state: MediaDownloadButtonState;
  label?: string;
  icon?: "download" | "cloud-download" | "retry";
  disabled?: boolean;
  progress?: number;
  progressLabel?: string;
  canCancel?: boolean;
  cancelling?: boolean;
  cancelLabel?: string;
  onCancel?: () => void;
  disclosure?: ReactNode;
  error?: string;
  onClick: () => void;
  className?: string;
};

/**
 * Shared media download control used across Chat, Favorites, and Moments.
 * Reuses `.media-download` / `.media-download-button` styling so photos, videos,
 * and files download consistently everywhere.
 */
export function MediaDownloadButton({
  state,
  label,
  icon,
  disabled = false,
  progress,
  progressLabel,
  canCancel = false,
  cancelling = false,
  cancelLabel,
  onCancel,
  disclosure,
  error,
  onClick,
  className = "",
}: MediaDownloadButtonProps) {
  const disclosureId = useId();
  const busy = state === "downloading" || state === "saving";
  const resolvedLabel =
    label ??
    (state === "saving"
      ? t("media.saving")
      : state === "downloading"
        ? t("media.downloading")
        : state === "failed"
          ? t("media.retry")
          : state === "unavailable"
            ? t("media.downloadUnavailable")
            : t("media.download"));
  const resolvedIcon = icon ?? (state === "failed" ? "retry" : "download");

  return (
    <div className={`media-download${className ? ` ${className}` : ""}`}>
      <button
        type="button"
        className="media-download-button"
        aria-describedby={disclosure ? disclosureId : undefined}
        disabled={disabled || busy || state === "unavailable"}
        onClick={onClick}
      >
        {busy ? (
          <Spinner size="xs" />
        ) : resolvedIcon === "retry" ? (
          <RotateCw size={14} strokeWidth={1.8} className="icon" aria-hidden="true" />
        ) : (
          <Icon name={resolvedIcon} />
        )}
        <span>{resolvedLabel}</span>
      </button>
      {disclosure && (
        <span className="download-disclosure" id={disclosureId} role="tooltip">
          {disclosure}
        </span>
      )}
      {state === "downloading" && (
        <>
          <progress aria-label={progressLabel || t("media.downloadProgress")} value={progress} max={100} />
          {progress !== undefined && <span className="download-percent">{progress}%</span>}
          {onCancel && (
            <button
              type="button"
              className="media-transfer-cancel"
              aria-label={cancelLabel || t("media.cancelDownload")}
              disabled={!canCancel || cancelling}
              onClick={onCancel}
            >
              {cancelling ? t("media.cancelling") : t("media.cancel")}
            </button>
          )}
        </>
      )}
      {error && (
        <small className="attachment-error" role="alert">
          {error}
        </small>
      )}
    </div>
  );
}
