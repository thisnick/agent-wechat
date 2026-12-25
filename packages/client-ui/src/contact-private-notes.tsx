import { useEffect, useId, useRef, useState, type ChangeEvent, type RefObject } from "react";
import type { Connection } from "./connection.ts";
import type { SaveState } from "./contact-editor.ts";
import { MAX_CONTACT_DESCRIPTION_BYTES } from "./contact-privacy.ts";
import { useContactRemarkImage, type RemarkImagePhase } from "./contact-remark-image.ts";
import { ContactRemarkImageDialog } from "./contact-remark-image-dialog.tsx";
import { SaveStatus } from "./contact-save-status.tsx";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { Icon } from "./ui.tsx";
import "./contact-private-notes.css";

const DESCRIPTION_COUNTER_THRESHOLD = Math.floor(MAX_CONTACT_DESCRIPTION_BYTES * 0.85);

export type NotesHeadingStatus =
  | { kind: "save"; state: SaveState; retry?: () => void; check: () => void; retryOriginal?: () => void }
  | { kind: "updating" }
  | { kind: "removed" }
  | { kind: "image_uncertain"; check: () => void }
  | null;

const SAVE_PRIORITY: Record<SaveState, number> = {
  uncertain: 6,
  failed: 5,
  saving: 4,
  syncing: 3,
  unsynced: 2,
  saved: 1,
};

/** Pick the single highest-priority status to display in the Private notes heading. */
export function resolvePrivateNotesHeadingStatus({
  remarkState,
  remarkRetry,
  descriptionState,
  descriptionRetry,
  imagePhase,
  checkEdit,
  retryOriginalEdit,
  checkImage,
}: {
  remarkState: SaveState | null;
  remarkRetry?: () => void;
  descriptionState: SaveState | null;
  descriptionRetry?: () => void;
  imagePhase: RemarkImagePhase;
  checkEdit: () => void;
  retryOriginalEdit?: () => void;
  checkImage: () => void;
}): NotesHeadingStatus {
  const candidates: { priority: number; status: Exclude<NotesHeadingStatus, null> }[] = [];
  const bothTextFailedRetry =
    remarkState === "failed" && descriptionState === "failed" && remarkRetry && descriptionRetry
      ? () => {
          remarkRetry();
          descriptionRetry();
        }
      : undefined;
  if (remarkState) {
    candidates.push({
      priority: SAVE_PRIORITY[remarkState],
      status: {
        kind: "save",
        state: remarkState,
        retry: remarkState === "failed" ? (bothTextFailedRetry ?? remarkRetry) : remarkRetry,
        check: checkEdit,
        retryOriginal: retryOriginalEdit,
      },
    });
  }
  if (descriptionState) {
    candidates.push({
      priority: SAVE_PRIORITY[descriptionState],
      status: {
        kind: "save",
        state: descriptionState,
        retry: descriptionState === "failed" ? (bothTextFailedRetry ?? descriptionRetry) : descriptionRetry,
        check: checkEdit,
        retryOriginal: retryOriginalEdit,
      },
    });
  }
  if (imagePhase === "uncertain") {
    candidates.push({ priority: 6, status: { kind: "image_uncertain", check: checkImage } });
  } else if (imagePhase === "failed") {
    candidates.push({ priority: 5, status: { kind: "save", state: "failed", check: checkImage } });
  } else if (imagePhase === "uploading" || imagePhase === "removing") {
    candidates.push({ priority: 4, status: { kind: "save", state: "saving", check: checkImage } });
  } else if (imagePhase === "updating") {
    candidates.push({ priority: 3, status: { kind: "updating" } });
  } else if (imagePhase === "unsynced") {
    candidates.push({ priority: 2, status: { kind: "save", state: "unsynced", check: checkImage } });
  } else if (imagePhase === "saved") {
    candidates.push({ priority: 1, status: { kind: "save", state: "saved", check: checkImage } });
  } else if (imagePhase === "removed") {
    candidates.push({ priority: 1, status: { kind: "removed" } });
  }
  if (candidates.length === 0) return null;
  candidates.sort((a, b) => b.priority - a.priority);
  return candidates[0].status;
}

/**
 * Unified "Private notes" group inside `ContactCard` for ordinary friends (remark,
 * private description, and private remark image behind one heading and one info icon),
 * collapsing empty description/image fields to compact add actions. For WeCom friends,
 * renders only the Remark field without description or image.
 */
export function ContactPrivateNotes({
  connection,
  account,
  friendId,
  contactName,
  isWeCom,
  locked,
  checking,
  remarkInput,
  remarkValue,
  remarkTooLong,
  remarkDetail,
  remarkState,
  remarkRetry,
  onRemarkChange,
  onRemarkBlur,
  descriptionInput,
  descriptionValue,
  descriptionBytes,
  descriptionTooLong,
  descriptionInvalidChars,
  descriptionEdited,
  descriptionDetail,
  descriptionState,
  descriptionRetry,
  onDescriptionChange,
  onDescriptionBlur,
  remarkImageRevision,
  remarkPending,
  dataReads,
  getDataReads,
  onCheckEdit,
  onRetryOriginalEdit,
  onRefreshContact,
  changed,
}: {
  connection: Connection;
  account: string;
  friendId: string;
  contactName: string;
  isWeCom: boolean;
  locked: boolean;
  checking: boolean;
  remarkInput: RefObject<HTMLInputElement | null>;
  remarkValue: string;
  remarkTooLong: boolean;
  remarkDetail: string | null;
  remarkState: SaveState | null;
  remarkRetry?: () => void;
  onRemarkChange: (value: string) => void;
  onRemarkBlur: () => void;
  descriptionInput: RefObject<HTMLTextAreaElement | null>;
  descriptionValue: string;
  descriptionBytes: number;
  descriptionTooLong: boolean;
  descriptionInvalidChars: boolean;
  descriptionEdited: boolean;
  descriptionDetail: string | null;
  descriptionState: SaveState | null;
  descriptionRetry?: () => void;
  onDescriptionChange: (value: string) => void;
  onDescriptionBlur: () => void;
  remarkImageRevision: string | null;
  remarkPending: boolean;
  dataReads: number;
  getDataReads: () => number;
  onCheckEdit: () => void;
  onRetryOriginalEdit?: () => void;
  onRefreshContact: () => void;
  changed: () => void;
}) {
  const remarkFieldId = useId();
  const descriptionFieldId = useId();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [descriptionExpanded, setDescriptionExpanded] = useState(false);
  const [descriptionFocused, setDescriptionFocused] = useState(false);
  const [lightboxOpen, setLightboxOpen] = useState(false);
  const scopeKey = `${account}\0${friendId}`;
  const [activeScope, setActiveScope] = useState(scopeKey);
  const pendingFocusDescription = useRef(false);

  if (activeScope !== scopeKey) {
    setActiveScope(scopeKey);
    setDescriptionExpanded(false);
    setDescriptionFocused(false);
    setLightboxOpen(false);
  }

  const supportsFullNotes = !isWeCom;
  const image = useContactRemarkImage({
    connection,
    account,
    contactId: friendId,
    revision: remarkImageRevision,
    remarkPending,
    dataReads,
    getDataReads,
    enabled: supportsFullNotes,
    refreshContact: onRefreshContact,
    changed,
  });

  useEffect(() => {
    if (!pendingFocusDescription.current || !descriptionExpanded) return;
    pendingFocusDescription.current = false;
    descriptionInput.current?.focus();
  }, [descriptionExpanded, descriptionInput]);

  // Close lightbox if the image disappears (e.g. removed or switched).
  useEffect(() => {
    if (lightboxOpen && !image.url) setLightboxOpen(false);
  }, [lightboxOpen, image.url]);

  // Collapse an intentionally cleared description back to the compact chip once unfocused and settled.
  useEffect(() => {
    if (
      descriptionExpanded &&
      !descriptionFocused &&
      !pendingFocusDescription.current &&
      !descriptionEdited &&
      !descriptionValue.trim() &&
      !descriptionDetail &&
      (!descriptionState || descriptionState === "saved")
    ) {
      setDescriptionExpanded(false);
    }
  }, [descriptionExpanded, descriptionFocused, descriptionEdited, descriptionValue, descriptionDetail, descriptionState]);

  const descriptionActive =
    supportsFullNotes &&
    (descriptionExpanded ||
      descriptionFocused ||
      descriptionEdited ||
      descriptionValue.length > 0 ||
      descriptionTooLong ||
      descriptionInvalidChars ||
      !!descriptionDetail ||
      descriptionState === "saving" ||
      descriptionState === "syncing" ||
      descriptionState === "failed" ||
      descriptionState === "uncertain");

  const imageInFlight = image.busy || image.updating;
  const showImageLoadingRow = supportsFullNotes && (imageInFlight || (image.loading && !image.url));
  const showImageCard = supportsFullNotes && !showImageLoadingRow && (image.hasImage || !!image.url);
  const showAddDescription = supportsFullNotes && !descriptionActive;
  const showAddImage = supportsFullNotes && !showImageLoadingRow && !showImageCard;

  const headingStatus = supportsFullNotes
    ? resolvePrivateNotesHeadingStatus({
        remarkState,
        remarkRetry,
        descriptionState,
        descriptionRetry,
        imagePhase: image.phase,
        checkEdit: onCheckEdit,
        retryOriginalEdit: onRetryOriginalEdit,
        checkImage: image.checkStatus,
      })
    : remarkState
      ? ({ kind: "save", state: remarkState, retry: remarkRetry, check: onCheckEdit, retryOriginal: onRetryOriginalEdit } as const)
      : null;

  const descriptionProblem = descriptionTooLong
    ? t("contactsUi.descriptionTooLong")
    : descriptionInvalidChars
      ? t("contactsUi.descriptionInvalidChars")
      : descriptionDetail;
  const showDescriptionCounter = descriptionBytes >= DESCRIPTION_COUNTER_THRESHOLD || descriptionTooLong;

  const openFilePicker = () => {
    if (locked || imageInFlight || image.actionPermissionDenied) return;
    fileInputRef.current?.click();
  };

  const handleFileChange = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    void image.upload(file);
  };

  const renderHeadingStatus = () => {
    if (!headingStatus) {
      return <span className="contact-save-status" role="status" />;
    }
    if (headingStatus.kind === "save") {
      return (
        <SaveStatus
          state={headingStatus.state}
          retry={headingStatus.retry}
          check={headingStatus.check}
          retryOriginal={headingStatus.retryOriginal}
          busy={checking || image.busy}
        />
      );
    }
    if (headingStatus.kind === "updating") {
      return (
        <span className="contact-save-status contact-save-syncing" role="status">
          <Spinner size="xs" />
          {t("contactsUi.updating")}
        </span>
      );
    }
    if (headingStatus.kind === "removed") {
      return (
        <span className="contact-save-status contact-save-saved" role="status">
          <Icon name="check" />
          {t("contactsUi.removedField")}
        </span>
      );
    }
    return (
      <span className="contact-save-status contact-save-uncertain" role="status">
        <Icon name="alert" />
        {t("contactsUi.notConfirmed")}
        <button type="button" disabled={checking || image.busy} onClick={headingStatus.check}>
          {t("contactsUi.check")}
        </button>
      </span>
    );
  };

  return (
    <div className="contact-remark contact-private-notes">
      <div className="contact-field-heading">
        <label htmlFor={remarkFieldId}>{t(supportsFullNotes ? "contactsUi.privateNotes" : "contactsUi.remark")}</label>
        {supportsFullNotes && (
          <InfoPopover label={t("contactsUi.aboutPrivateNotes")} align="start">
            {t("contactsUi.privateNotesPopover")}
          </InfoPopover>
        )}
        {renderHeadingStatus()}
      </div>

      <input
        ref={remarkInput}
        id={remarkFieldId}
        className="contact-remark-input"
        value={remarkValue}
        placeholder={t("contactsUi.remarkPlaceholder")}
        aria-label={t("contactsUi.remark")}
        disabled={locked}
        aria-invalid={remarkTooLong || !!remarkDetail || undefined}
        onChange={(e) => onRemarkChange(e.target.value)}
        onBlur={onRemarkBlur}
      />
      {(remarkTooLong || remarkDetail) && (
        <small className="contact-field-problem" role="alert">
          {remarkTooLong ? t("contactsUi.remarkTooLong") : remarkDetail}
        </small>
      )}

      {descriptionActive && (
        <div className="contact-description-wrap">
          <textarea
            ref={descriptionInput}
            id={descriptionFieldId}
            rows={2}
            value={descriptionValue}
            placeholder={t("contactsUi.descriptionPlaceholder")}
            aria-label={t("contactsUi.privateDescription")}
            disabled={locked}
            aria-invalid={descriptionTooLong || descriptionInvalidChars || !!descriptionDetail || undefined}
            onFocus={() => {
              setDescriptionFocused(true);
              setDescriptionExpanded(true);
            }}
            onChange={(e) => {
              setDescriptionExpanded(true);
              onDescriptionChange(e.target.value);
            }}
            onBlur={() => {
              setDescriptionFocused(false);
              onDescriptionBlur();
              if (!descriptionEdited && !descriptionValue.trim() && !descriptionDetail && !descriptionState) {
                setDescriptionExpanded(false);
              }
            }}
          />
          {showDescriptionCounter && (
            <div className={`contact-description-meta${descriptionTooLong ? " is-over" : ""}`}>
              {t("contactsUi.descriptionByteCount", { used: descriptionBytes, max: MAX_CONTACT_DESCRIPTION_BYTES })}
            </div>
          )}
          {descriptionProblem && (
            <small className="contact-field-problem" role="alert">
              {descriptionProblem}
            </small>
          )}
        </div>
      )}

      {showImageLoadingRow && (
        <div className="contact-remark-image-loading" role="status">
          <Spinner size="xs" tone="accent" />
          <span>
            {t(
              image.phase === "uploading"
                ? "contactsUi.uploadingImage"
                : image.phase === "removing"
                  ? "contactsUi.removingImage"
                  : image.phase === "updating"
                    ? "contactsUi.updating"
                    : "contactsUi.loadingImage",
            )}
          </span>
        </div>
      )}

      {showImageCard && (
        <div className="contact-remark-image-card">
          {image.url ? (
            <button type="button" className="contact-remark-image-thumb" aria-label={t("contactsUi.viewRemarkImage")} onClick={() => setLightboxOpen(true)}>
              <img src={image.url} alt={t("contactsUi.remarkImageAlt", { name: contactName })} />
              <span className="contact-remark-image-zoom" aria-hidden="true">
                <Icon name="zoom-in" />
              </span>
            </button>
          ) : (
            <span className="contact-remark-image-thumb is-unavailable" aria-hidden="true">
              <Icon name="image-off" />
            </span>
          )}
          {!image.url && (image.loadPermissionDenied || image.loadError) && (
            <span className="contact-remark-image-status">
              {image.loadPermissionDenied ? t("contactsUi.remarkImageReadPermission") : t("contactsUi.remarkImageUnavailable")}
            </span>
          )}
          <div className="contact-remark-image-actions">
            {!image.url && image.loadError && !image.loadPermissionDenied && (
              <button type="button" className="contact-remark-image-btn" disabled={image.loading} onClick={image.retryLoad}>
                {t("contactsUi.retry")}
              </button>
            )}
            <button
              type="button"
              className="contact-remark-image-btn"
              disabled={locked || imageInFlight || image.actionPermissionDenied}
              onClick={openFilePicker}
            >
              {t("contactsUi.replaceImage")}
            </button>
            <button
              type="button"
              className="contact-remark-image-btn is-danger"
              disabled={locked || imageInFlight || image.actionPermissionDenied}
              onClick={() => void image.remove()}
            >
              {t("contactsUi.removeImage")}
            </button>
          </div>
        </div>
      )}

      {supportsFullNotes && (showAddDescription || showAddImage) && (
        <div className="contact-notes-add-row">
          {showAddDescription && (
            <button
              type="button"
              className="contact-note-chip-btn"
              disabled={locked}
              onClick={() => {
                pendingFocusDescription.current = true;
                setDescriptionExpanded(true);
              }}
            >
              <Icon name="plus" />
              <span>{t("contactsUi.addDescription")}</span>
            </button>
          )}
          {showAddImage && (
            <button type="button" className="contact-note-chip-btn" disabled={locked || imageInFlight || image.actionPermissionDenied} onClick={openFilePicker}>
              <Icon name="image-plus" />
              <span>{t("contactsUi.addImage")}</span>
            </button>
          )}
        </div>
      )}

      {supportsFullNotes && image.actionError && (
        <small className="contact-field-problem" role="alert">
          {image.actionError}
        </small>
      )}

      {supportsFullNotes && (
        <input
          ref={fileInputRef}
          type="file"
          className="sr-only"
          accept="image/jpeg,image/png,image/webp,image/gif"
          aria-label={t("contactsUi.chooseRemarkImage")}
          tabIndex={-1}
          onChange={handleFileChange}
        />
      )}

      {lightboxOpen && image.url && (
        <ContactRemarkImageDialog
          contactName={contactName}
          src={image.url}
          busy={image.busy}
          disabled={locked || image.actionPermissionDenied}
          onReplace={() => {
            setLightboxOpen(false);
            openFilePicker();
          }}
          onRemove={() => {
            setLightboxOpen(false);
            void image.remove();
          }}
          onClose={() => setLightboxOpen(false)}
        />
      )}
    </div>
  );
}
