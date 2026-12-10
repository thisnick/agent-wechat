import { AlertCircle, ChevronDown, ChevronRight, Film, ImagePlus, Plus, Trash2, Upload, X } from "lucide-react";
import { useRef } from "react";
import { t } from "../i18n.ts";
import { InfoPopover } from "../info-popover.tsx";
import {
  MAX_MOMENT_PHOTOS,
  parseAdvancedMomentPayload,
  type MomentComposerCover,
  type MomentComposerPhoto,
  type MomentComposerVideo,
} from "./moment-composer-state.ts";
import { formatMomentDuration } from "./moment-helpers.ts";

/** 82x82 rounded thumbnail grid for 1-9 photos with `+` tile, `×` remove buttons, and live `N / 9 photos` counter. */
export function MomentPhotoStrip({
  photos,
  disabled,
  onAddFiles,
  onRemove,
}: {
  photos: readonly MomentComposerPhoto[];
  disabled?: boolean;
  onAddFiles: (files: FileList) => void;
  onRemove: (id: string) => void;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  return (
    <div className="moments-composer-media-block">
      <input
        ref={inputRef}
        type="file"
        accept="image/*"
        multiple
        hidden
        disabled={disabled}
        onChange={(event) => {
          if (event.target.files?.length) onAddFiles(event.target.files);
          event.target.value = "";
        }}
      />
      <div className="moments-photo-strip">
        {photos.map((photo) => (
          <div key={photo.id} className="moments-photo-thumb">
            <img src={photo.previewUrl} alt={photo.name} />
            <button
              type="button"
              className="moments-photo-thumb-remove"
              aria-label={t("moments.composerRemovePhoto")}
              disabled={disabled}
              onClick={() => onRemove(photo.id)}
            >
              <X size={12} strokeWidth={2.4} aria-hidden="true" />
            </button>
          </div>
        ))}
        {photos.length < MAX_MOMENT_PHOTOS && (
          <button
            type="button"
            className="moments-photo-add-tile"
            aria-label={t("moments.composerAddPhotos")}
            disabled={disabled}
            onClick={() => inputRef.current?.click()}
          >
            <Plus size={20} strokeWidth={1.8} aria-hidden="true" />
          </button>
        )}
      </div>
      <div className="moments-photo-counter">{t("moments.composerPhotoCounter", { count: photos.length, max: MAX_MOMENT_PHOTOS })}</div>
    </div>
  );
}

/** Single video selector with pre-upload duration check (`> 1` and `<= 30` seconds) and preview. */
export function MomentVideoPicker({
  video,
  disabled,
  onSelectFile,
  onRemove,
}: {
  video: MomentComposerVideo | null;
  disabled?: boolean;
  onSelectFile: (file: File) => void;
  onRemove: () => void;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  const durationLabel = video?.durationSeconds != null ? formatMomentDuration(video.durationSeconds) : "";

  return (
    <div className="moments-composer-media-block">
      <input
        ref={inputRef}
        type="file"
        accept="video/*"
        hidden
        disabled={disabled}
        onChange={(event) => {
          const picked = event.target.files?.[0];
          if (picked) onSelectFile(picked);
          event.target.value = "";
        }}
      />
      {!video ? (
        <button type="button" className="moments-video-drop" disabled={disabled} onClick={() => inputRef.current?.click()}>
          <Film size={20} strokeWidth={1.7} aria-hidden="true" />
          <strong>{t("moments.composerChooseVideo")}</strong>
          <span>{t("moments.composerVideoHint")}</span>
        </button>
      ) : (
        <div className="moments-video-preview-card">
          <div className="moments-video-preview-thumb">
            <video src={video.previewUrl} preload="metadata" muted playsInline />
            {durationLabel && <span className="moments-video-preview-dur">{durationLabel}</span>}
          </div>
          <div className="moments-video-preview-meta">
            <strong className="moments-video-preview-name">{video.name}</strong>
            <span className="moments-video-preview-sub">
              {video.checking
                ? t("moments.composerVideoChecking")
                : durationLabel
                  ? `${durationLabel} · ${t("moments.composerVideoHint")}`
                  : t("moments.composerVideoHint")}
            </span>
            <div className="moments-video-preview-actions">
              <button type="button" className="moments-text-btn" disabled={disabled} onClick={() => inputRef.current?.click()}>
                {t("moments.composerReplaceVideo")}
              </button>
              <button type="button" className="moments-text-btn is-danger" disabled={disabled} onClick={onRemove}>
                <Trash2 size={12} aria-hidden="true" />
                {t("moments.composerRemoveVideo")}
              </button>
            </div>
          </div>
        </div>
      )}
      {video?.durationError && (
        <div className="moments-inline-error" role="alert">
          <AlertCircle size={14} aria-hidden="true" />
          <span>{video.durationError}</span>
        </div>
      )}
    </div>
  );
}

/** Structured fields for `link` and `article` posts, including optional uploaded or URL cover image. */
export function MomentShareFields({
  kind,
  title,
  url,
  accountName,
  cover,
  disabled,
  onTitleChange,
  onUrlChange,
  onAccountNameChange,
  onCoverModeChange,
  onCoverUrlChange,
  onCoverFileChange,
  onClearCover,
}: {
  kind: "link" | "article";
  title: string;
  url: string;
  accountName: string;
  cover: MomentComposerCover;
  disabled?: boolean;
  onTitleChange: (value: string) => void;
  onUrlChange: (value: string) => void;
  onAccountNameChange: (value: string) => void;
  onCoverModeChange: (mode: "none" | "upload" | "url") => void;
  onCoverUrlChange: (value: string) => void;
  onCoverFileChange: (file: File) => void;
  onClearCover: () => void;
}) {
  const coverInputRef = useRef<HTMLInputElement>(null);

  return (
    <div className="moments-share-fields">
      <label className="moments-field">
        <span>{t("moments.composerTitleLabel")}</span>
        <input
          type="text"
          value={title}
          placeholder={t("moments.composerTitlePlaceholder")}
          disabled={disabled}
          onChange={(event) => onTitleChange(event.target.value)}
        />
      </label>

      <label className="moments-field">
        <span>{t("moments.composerUrlLabel")}</span>
        <input
          type="url"
          value={url}
          placeholder={t("moments.composerUrlPlaceholder")}
          disabled={disabled}
          onChange={(event) => onUrlChange(event.target.value)}
        />
      </label>

      {kind === "article" && (
        <label className="moments-field">
          <span>{t("moments.composerAccountNameLabel")}</span>
          <input
            type="text"
            value={accountName}
            placeholder={t("moments.composerAccountNamePlaceholder")}
            disabled={disabled}
            onChange={(event) => onAccountNameChange(event.target.value)}
          />
        </label>
      )}

      <div className="moments-field">
        <div className="moments-cover-head">
          <span>{t("moments.composerCoverLabel")}</span>
          <fieldset className="moments-cover-modes" aria-label={t("moments.composerCoverLabel")}>
            <button
              type="button"
              className={`moments-cover-mode-btn${cover.mode === "none" ? " is-active" : ""}`}
              disabled={disabled}
              onClick={() => onCoverModeChange("none")}
            >
              {t("moments.composerCoverNone")}
            </button>
            <button
              type="button"
              className={`moments-cover-mode-btn${cover.mode === "file" ? " is-active" : ""}`}
              disabled={disabled}
              onClick={() => coverInputRef.current?.click()}
            >
              <Upload size={11} aria-hidden="true" />
              {t("moments.composerCoverUpload")}
            </button>
            <button
              type="button"
              className={`moments-cover-mode-btn${cover.mode === "url" ? " is-active" : ""}`}
              disabled={disabled}
              onClick={() => onCoverModeChange("url")}
            >
              {t("moments.composerCoverUrl")}
            </button>
          </fieldset>
        </div>

        <input
          ref={coverInputRef}
          type="file"
          accept="image/jpeg,image/png,image/bmp,image/*"
          hidden
          disabled={disabled}
          onChange={(event) => {
            const picked = event.target.files?.[0];
            if (picked) onCoverFileChange(picked);
            event.target.value = "";
          }}
        />

        {cover.mode === "url" && (
          <input
            type="url"
            value={cover.url}
            placeholder={t("moments.composerCoverUrlPlaceholder")}
            aria-label={t("moments.composerCoverUrl")}
            disabled={disabled}
            onChange={(event) => onCoverUrlChange(event.target.value)}
          />
        )}

        {cover.mode === "file" && (
          <div className="moments-cover-file-row">
            <img src={cover.previewUrl} alt={cover.name} className="moments-cover-thumb" />
            <span className="moments-cover-file-name">{cover.name}</span>
            <button type="button" className="moments-text-btn" disabled={disabled} onClick={() => coverInputRef.current?.click()}>
              <ImagePlus size={12} aria-hidden="true" />
              {t("moments.composerCoverUpload")}
            </button>
            <button type="button" className="moments-text-btn is-danger" disabled={disabled} onClick={onClearCover}>
              {t("moments.composerCoverRemove")}
            </button>
          </div>
        )}
      </div>
    </div>
  );
}

/** Collapsed `Advanced payload` disclosure with canonical `InfoPopover` for raw `MomentPostRequest` JSON. */
export function MomentAdvancedDisclosure({
  open,
  value,
  disabled,
  onToggle,
  onChange,
  onClear,
}: {
  open: boolean;
  value: string;
  disabled?: boolean;
  onToggle: () => void;
  onChange: (value: string) => void;
  onClear: () => void;
}) {
  const hasJson = open && value.trim().length > 0;
  const validation = hasJson ? parseAdvancedMomentPayload(value) : null;

  return (
    <section className="moments-advanced-section">
      <div className="moments-advanced-head">
        <button type="button" className="moments-advanced-toggle" aria-expanded={open} disabled={disabled} onClick={onToggle}>
          {open ? <ChevronDown size={14} strokeWidth={1.8} aria-hidden="true" /> : <ChevronRight size={14} strokeWidth={1.8} aria-hidden="true" />}
          <span>{t("moments.composerAdvancedTitle")}</span>
        </button>
        <InfoPopover label={t("moments.composerAdvancedInfoLabel")} description={t("moments.composerAdvancedInfoBody")} side="top" align="start" />
        {hasJson && (
          <button type="button" className="moments-text-btn moments-advanced-clear" disabled={disabled} onClick={onClear}>
            {t("moments.composerAdvancedClear")}
          </button>
        )}
      </div>

      {open && (
        <div className="moments-advanced-body">
          {hasJson && <p className="moments-advanced-note">{t("moments.composerAdvancedActive")}</p>}
          <textarea
            className="moments-advanced-textarea"
            rows={5}
            spellCheck={false}
            value={value}
            disabled={disabled}
            placeholder={t("moments.composerAdvancedPlaceholder")}
            aria-label={t("moments.composerAdvancedTitle")}
            onChange={(event) => onChange(event.target.value)}
          />
          {validation && !validation.ok && (
            <div className="moments-inline-error" role="alert">
              <AlertCircle size={14} aria-hidden="true" />
              <span>{validation.error}</span>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
