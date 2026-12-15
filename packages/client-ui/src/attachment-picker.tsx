import { useEffect, useRef, useState, type RefObject } from "react";
import type { Connection } from "./connection.ts";
import { mediaSetEligibility, type AttachmentDraft } from "./attachment-drafts.ts";
import { t } from "./i18n.ts";
import { Button, CloseButton, Icon } from "./ui.tsx";
import { bindComposerAttachments, accountAttachmentLimits, type ReviewedAttachment } from "./composer-attachments.ts";
import { ComposerHelp } from "./composer-help.tsx";

export function AttachmentPicker({
  connection,
  account,
  threadId,
  enabled,
  mediaKinds,
  capabilities,
  composerRef,
  focusMessage,
}: {
  connection: Connection;
  account: string;
  threadId: string | null;
  enabled: boolean;
  mediaKinds: readonly string[];
  capabilities: Record<string, unknown>;
  composerRef: RefObject<HTMLDivElement | null>;
  focusMessage: () => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  const [error, setError] = useState(""),
    [dragging, setDragging] = useState(false);
  function choose(files: File[]) {
    if (!enabled || !threadId) {
      setError(t("attachmentPicker.attachmentsArenTAvailableConversation"));
      return;
    }
    try {
      connection.attachmentDrafts.add(account, threadId, files, mediaKinds, accountAttachmentLimits(capabilities));
      setError("");
      focusMessage();
    } catch (error) {
      setError(error instanceof Error ? error.message : t("attachmentPicker.couldnTSelectTheseFiles"));
    }
  }
  useEffect(() => {
    const root = composerRef.current;
    if (root) return bindComposerAttachments(root, choose, (value) => setDragging(value && enabled && !!threadId));
  }, [connection, account, threadId, enabled, mediaKinds, capabilities, composerRef]);
  useEffect(() => {
    if (!enabled) setDragging(false);
  }, [enabled]);
  return (
    <>
      <Button icon="attach" label={t("attachmentPicker.attachFile")} disabled={!enabled || !threadId} onClick={() => input.current?.click()} />
      <input
        ref={input}
        className="attachment-input"
        type="file"
        multiple
        aria-label={t("attachmentPicker.chooseAttachment")}
        onChange={(event) => {
          const files = Array.from(event.target.files ?? []);
          event.target.value = "";
          if (files.length) choose(files);
        }}
      />
      {dragging && (
        <span className="composer-drop-hint" role="status">
          <Icon name="attach" /> {t("attachmentPicker.dropAttach")}
        </span>
      )}
      {error && (
        <span className="attachment-error" role="alert">
          {error}
        </span>
      )}
    </>
  );
}

export function AttachmentTray({
  draft,
  remove,
  quality,
  asSet,
}: {
  draft: AttachmentDraft;
  remove: (id: string) => void;
  quality: (original: boolean) => void;
  asSet?: (value: boolean) => void;
}) {
  if (!draft.files.length) return null;
  const images = draft.files.some((item) => item.kind === "image"),
    videos = draft.files.some((item) => item.kind === "video");
  const setEligibility = mediaSetEligibility(draft.files);
  return (
    <section className="composer-attachments" aria-label={t("attachmentPicker.stagedAttachments")}>
      <div className="composer-attachments-head">
        <span>{t("attachmentPicker.attachmentCount", { count: draft.files.length })}</span>
      </div>
      <ul className="composer-attachment-list">
        {draft.files.map((item) => (
          <li key={item.id} className="composer-attachment">
            <AttachmentPreview item={item} />
            <CloseButton
              size="sm"
              label={t("attachmentPicker.remove", { name: item.file.name })}
              disabled={!!draft.submission}
              onClick={() => remove(item.id)}
            />
          </li>
        ))}
      </ul>
      {(images || videos) && (
        <div className="composer-attachment-options">
          <div className="composer-attachment-option composer-original-quality">
            <label>
              <input type="checkbox" checked={draft.quality === "original"} disabled={!!draft.submission} onChange={(event) => quality(event.target.checked)} />
              {t("attachmentPicker.originalMediaQuality")}
            </label>
            <ComposerHelp label={t("attachmentPicker.aboutOriginalMediaQuality")}>
              {images && <span>{t("attachmentPicker.includeFullResolutionImage")}</span>}
              {videos && <span>{t("attachmentPicker.includeUnchangedVideoFileAlongside")}</span>}
            </ComposerHelp>
          </div>
          {setEligibility.visible && asSet && (
            <div className="composer-attachment-option">
              <label className={!setEligibility.enabled || draft.submission ? "is-disabled" : undefined}>
                <input
                  type="checkbox"
                  checked={draft.asSet && setEligibility.enabled}
                  disabled={Boolean(draft.submission) || !setEligibility.enabled}
                  onChange={(event) => asSet(event.target.checked)}
                />
                {t("attachmentPicker.sendAsSet")}
              </label>
              <ComposerHelp label={t("attachmentPicker.aboutSendAsSet")}>
                <span>{t("attachmentPicker.sendAsSetHelp")}</span>
                {setEligibility.hasOtherFiles && <span>{t("attachmentPicker.sendAsSetOnlyMediaHint")}</span>}
              </ComposerHelp>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
function AttachmentPreview({ item: { file, kind } }: { item: ReviewedAttachment }) {
  const [url, setUrl] = useState(""),
    [previewFailed, setPreviewFailed] = useState(false);
  useEffect(() => {
    setPreviewFailed(false);
    if (kind === "file") return;
    const object = URL.createObjectURL(file);
    setUrl(object);
    return () => URL.revokeObjectURL(object);
  }, [file, kind]);
  const size = file.size < 1024 * 1024 ? `${Math.ceil(file.size / 1024)} KB` : `${(file.size / 1024 / 1024).toFixed(1)} MB`;
  return (
    <>
      {url && kind === "image" && <img className="attachment-review-preview" src={url} alt={t("attachmentPicker.stagedImage")} />}
      {url && kind === "video" && !previewFailed && (
        <video
          className="attachment-review-preview"
          src={url}
          muted
          preload="metadata"
          aria-label={t("attachmentPicker.stagedVideo")}
          onError={() => setPreviewFailed(true)}
        />
      )}
      {kind === "video" && previewFailed && <p className="field-help">{t("attachmentPicker.videoPreviewUnavailable")}</p>}
      <div className="attachment-file">
        <Icon name={kind === "image" ? "image" : kind === "video" ? "play" : "file"} />
        <span>
          <strong>{file.name}</strong>
          <small>
            {kind === "file" ? t("attachmentPicker.file") : kind === "image" ? t("attachmentPicker.image") : t("attachmentPicker.video")} · {size}
          </small>
        </span>
      </div>
    </>
  );
}
