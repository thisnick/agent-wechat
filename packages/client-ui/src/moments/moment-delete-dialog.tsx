import { AlertCircle } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { ModalHeader } from "../primitives/modal-header.tsx";
import { isMomentNotFoundError, momentErrorMessage } from "./moment-errors.ts";

export type DeleteMomentOutcome = {
  id: string;
  profileError: string | null;
};

/**
 * Confirmation `<dialog>` for deleting one of the account's own Moments posts.
 * Calls `client.deleteMoment(accountId, postId)` without an idempotency key (safe to retry).
 */
export function MomentDeleteDialog({
  connection,
  accountId,
  postId,
  onDeleted,
  onClose,
}: {
  connection: Connection;
  accountId: string;
  postId: string;
  onDeleted: (outcome: DeleteMomentOutcome) => void;
  onClose: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const headingId = useId();
  const descriptionId = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const dialog = dialogRef.current;
    const focused = document.activeElement;
    dialog?.showModal();
    cancelRef.current?.focus();
    return () => {
      dialog?.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);

  async function handleConfirm() {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const result = await connection.session.client.deleteMoment(accountId, postId);
      connection.momentMedia.evictPost(accountId, postId);
      onDeleted({ id: result.id, profileError: result.profileError });
      onClose();
    } catch (caught) {
      if (isMomentNotFoundError(caught)) {
        connection.momentMedia.evictPost(accountId, postId);
        onDeleted({ id: postId, profileError: null });
        onClose();
        return;
      }
      setError(momentErrorMessage(caught));
      setBusy(false);
    }
  }

  return createPortal(
    <dialog
      ref={dialogRef}
      className="modal moments-delete-modal"
      aria-labelledby={headingId}
      aria-describedby={descriptionId}
      onMouseDown={(event) => {
        if (event.target === dialogRef.current && !busy) onClose();
      }}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onClose();
      }}
    >
      <ModalHeader title={t("moments.deletePostTitle")} titleId={headingId} />
      <p id={descriptionId} className="moments-delete-copy">
        {t("moments.deletePostBody")}
      </p>
      {error && (
        <div className="moments-inline-error" role="alert">
          <AlertCircle size={14} aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      <div className="moments-delete-actions">
        <button ref={cancelRef} type="button" className="moments-btn-secondary" disabled={busy} onClick={onClose}>
          {t("moments.cancel")}
        </button>
        <button type="button" className="moments-confirm-danger moments-delete-submit" disabled={busy} onClick={() => void handleConfirm()}>
          {busy ? t("moments.deleting") : t("moments.delete")}
        </button>
      </div>
    </dialog>,
    document.body,
  );
}
