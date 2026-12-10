import { useEffect, useRef, useState } from "react";
import { ImagePlus, Paperclip, X } from "lucide-react";
import type { Connection } from "../connection.ts";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import { selectNoteFilesToAdd, type NoteDraftAttachment } from "./favorite-note-helpers.ts";
import { FavoriteAttachmentThumb } from "./favorite-sidebar-thumb.tsx";
import { NOTE_MEDIA_LIMIT, favoriteTypeLabel } from "./favorites-helpers.ts";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";

/** Manage draft note attachments with safe local Blob preview lifecycle and 30-item limit. */
export function useNoteDraftAttachments(initial: readonly NoteDraftAttachment[] = []) {
  const [attachments, setAttachments] = useState<NoteDraftAttachment[]>(() => [...initial]);
  const [attachmentError, setAttachmentError] = useState("");
  const ownedUrlsRef = useRef(new Set<string>());

  useEffect(
    () => () => {
      for (const url of ownedUrlsRef.current) URL.revokeObjectURL(url);
      ownedUrlsRef.current.clear();
    },
    [],
  );

  function addFiles(files: File[]) {
    const { accepted, error } = selectNoteFilesToAdd(attachments.length, files);
    setAttachmentError(error);
    if (accepted.length === 0) return;
    const additions: NoteDraftAttachment[] = accepted.map(({ file, mediaKind }) => {
      let previewUrl: string | null = null;
      if (mediaKind === "image") {
        previewUrl = URL.createObjectURL(file);
        ownedUrlsRef.current.add(previewUrl);
      }
      return {
        kind: "new",
        key: `new:${crypto.randomUUID()}`,
        mediaKind,
        file,
        name: file.name || favoriteTypeLabel(mediaKind),
        size: file.size,
        contentType: file.type || "application/octet-stream",
        previewUrl,
      };
    });
    setAttachments((current) => [...current, ...additions]);
  }

  function removeAttachment(key: string) {
    setAttachmentError("");
    setAttachments((current) => {
      const removed = current.find((item) => item.key === key);
      if (removed?.kind === "new" && removed.previewUrl && ownedUrlsRef.current.delete(removed.previewUrl)) {
        URL.revokeObjectURL(removed.previewUrl);
      }
      return current.filter((item) => item.key !== key);
    });
  }

  return {
    attachments,
    attachmentError,
    setAttachmentError,
    addFiles,
    removeAttachment,
  };
}

const MEDIA_ACCEPT =
  "image/jpeg,image/png,image/gif,image/webp,image/bmp,video/mp4,video/quicktime,video/3gpp,video/3gpp2,video/mj2,.jpg,.jpeg,.png,.gif,.webp,.bmp,.mp4,.mov,.3gp,.3g2,.mj2";

/**
 * Shared rich-note attachment strip for `FavoriteCreate` and `FavoriteNoteEditor`:
 * displays existing stored attachments (reusing Favorites media thumbnails) alongside
 * newly picked pictures, videos and files up to the 30-item limit.
 */
export function FavoriteNoteAttachments({
  connection,
  account,
  favoriteId,
  attachments,
  disabled,
  error,
  onAddFiles,
  onRemove,
}: {
  connection: Connection;
  account: string;
  favoriteId?: number;
  attachments: readonly NoteDraftAttachment[];
  disabled: boolean;
  error: string;
  onAddFiles: (files: File[]) => void;
  onRemove: (key: string) => void;
}) {
  const mediaInputRef = useRef<HTMLInputElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const atLimit = attachments.length >= NOTE_MEDIA_LIMIT;

  function handleInputChange(event: React.ChangeEvent<HTMLInputElement>) {
    const files = event.target.files ? Array.from(event.target.files) : [];
    event.target.value = "";
    if (files.length > 0) onAddFiles(files);
  }

  return (
    <section className="fav-note-attachments" aria-label={t("favorites.attachmentsHeading")}>
      <div className="fav-note-att-toolbar">
        <div className="fav-note-att-buttons">
          <input ref={mediaInputRef} type="file" multiple accept={MEDIA_ACCEPT} className="sr-only" onChange={handleInputChange} />
          <input ref={fileInputRef} type="file" multiple className="sr-only" onChange={handleInputChange} />
          <button type="button" className="fav-note-att-add" disabled={disabled || atLimit} onClick={() => mediaInputRef.current?.click()}>
            <ImagePlus size={14} aria-hidden="true" />
            <span>{t("favorites.addMedia")}</span>
          </button>
          <button type="button" className="fav-note-att-add" disabled={disabled || atLimit} onClick={() => fileInputRef.current?.click()}>
            <Paperclip size={14} aria-hidden="true" />
            <span>{t("favorites.addFiles")}</span>
          </button>
        </div>
        {attachments.length > 0 && (
          <span className="fav-note-att-count">{t("favorites.attachmentsCount", { count: attachments.length, max: NOTE_MEDIA_LIMIT })}</span>
        )}
      </div>

      {error && (
        <p className="fav-note-att-error" role="alert">
          {error}
        </p>
      )}

      {attachments.length > 0 && (
        <div className="fav-note-att-list">
          {attachments.map((att) => {
            if (att.kind === "existing") {
              const label = att.item.title?.trim() || favoriteTypeLabel(att.item.type);
              const meta = [att.item.format?.replace(/^\./, "").toUpperCase(), att.item.size != null && att.item.size > 0 ? fileSize(att.item.size) : null]
                .filter(Boolean)
                .join(" · ");
              return (
                <div key={att.key} className="fav-note-att-row">
                  {favoriteId != null ? (
                    <FavoriteAttachmentThumb connection={connection} account={account} favoriteId={favoriteId} item={att.item} />
                  ) : (
                    <span className="fav-note-att-icon">
                      <FavoriteTypeIcon type={att.item.type} size={16} />
                    </span>
                  )}
                  <span className="fav-note-att-copy">
                    <strong className="fav-meta-name">{label}</strong>
                    {meta && <span className="fav-meta-sub">{meta}</span>}
                  </span>
                  <button
                    type="button"
                    className="fav-note-att-remove"
                    aria-label={t("favorites.removeAttachment", { name: label })}
                    disabled={disabled}
                    onClick={() => onRemove(att.key)}
                  >
                    <X size={13} aria-hidden="true" />
                  </button>
                </div>
              );
            }

            return (
              <div key={att.key} className="fav-note-att-row">
                {att.mediaKind === "image" && att.previewUrl ? (
                  <span className="fav-note-att-thumb">
                    <img src={att.previewUrl} alt="" />
                  </span>
                ) : (
                  <span className="fav-note-att-icon">
                    <FavoriteTypeIcon type={att.mediaKind} size={16} />
                  </span>
                )}
                <span className="fav-note-att-copy">
                  <strong className="fav-meta-name">{att.name}</strong>
                  <span className="fav-meta-sub">{fileSize(att.size)}</span>
                </span>
                <button
                  type="button"
                  className="fav-note-att-remove"
                  aria-label={t("favorites.removeAttachment", { name: att.name })}
                  disabled={disabled}
                  onClick={() => onRemove(att.key)}
                >
                  <X size={13} aria-hidden="true" />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
