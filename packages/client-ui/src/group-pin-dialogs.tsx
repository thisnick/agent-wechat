import { useId, useRef } from "react";
import type { GroupPin, NativeMessage } from "@agent-wechat/shared";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { messageSummary } from "./thread-preview.ts";
import { Icon } from "./ui.tsx";

export type GroupPinDialogState =
  | { kind: "confirm-pin"; message: NativeMessage; error?: { message: string; uncertain: boolean } | null }
  | { kind: "confirm-replace"; message: NativeMessage; earliestPin?: GroupPin; error?: { message: string; uncertain: boolean } | null }
  | { kind: "confirm-unpin"; pin: GroupPin; error?: { message: string; uncertain: boolean } | null };

function PinPreview({ sender, text }: { sender?: string | null; text: string }) {
  return (
    <blockquote className="group-pin-dialog-preview">
      {sender ? (
        <>
          <strong>{sender}:</strong> {emojiText(text)}
        </>
      ) : (
        emojiText(text)
      )}
    </blockquote>
  );
}

/** Shared confirmation dialog for pinning, replacing the earliest pin at the 5-pin limit, and unpinning. */
export function GroupPinDialog({
  dialog,
  busy,
  canConfirm,
  connected,
  resolveName,
  onConfirmPin,
  onConfirmReplace,
  onConfirmUnpin,
  onRefreshPins,
  onClose,
}: {
  dialog: GroupPinDialogState;
  busy: boolean;
  canConfirm: boolean;
  connected: boolean;
  resolveName: (id: string) => string;
  onConfirmPin: (message: NativeMessage) => void;
  onConfirmReplace: (message: NativeMessage, earliestPin?: GroupPin) => void;
  onConfirmUnpin: (pin: GroupPin) => void;
  onRefreshPins: () => void;
  onClose: () => void;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const descriptionId = useId();

  let title: string;
  let description: string;
  let previewSender: string | null = null;
  let previewText = "";
  let confirmLabel: string;
  let onConfirm: () => void;

  if (dialog.kind === "confirm-pin") {
    title = t("groupPins.pinMessageTitle");
    description = t("groupPins.pinMessageConfirm");
    const summary = messageSummary(dialog.message, t("messageActions.you"));
    previewSender = dialog.message.direction === "outgoing" ? t("messageActions.you") : dialog.message.senderId ? resolveName(dialog.message.senderId) : null;
    previewText = summary.text.slice(0, 240);
    confirmLabel = busy ? t("groupPins.pinning") : t("groupPins.pinAction");
    onConfirm = () => onConfirmPin(dialog.message);
  } else if (dialog.kind === "confirm-replace") {
    title = t("groupPins.limitReachedTitle");
    description = t("groupPins.limitReachedConfirm");
    previewSender = dialog.earliestPin?.senderId ? resolveName(dialog.earliestPin.senderId) : null;
    previewText = dialog.earliestPin?.summary ?? "";
    confirmLabel = busy ? t("groupPins.pinning") : t("groupPins.replaceEarliestPin");
    onConfirm = () => onConfirmReplace(dialog.message, dialog.earliestPin);
  } else {
    title = t("groupPins.unpinMessageTitle");
    description = t("groupPins.unpinMessageConfirm");
    previewSender = dialog.pin.senderId ? resolveName(dialog.pin.senderId) : null;
    previewText = dialog.pin.summary;
    confirmLabel = busy ? t("groupPins.unpinning") : t("groupPins.unpinAction");
    onConfirm = () => onConfirmUnpin(dialog.pin);
  }

  return (
    <Dialog
      className="group-pin-dialog"
      size="sm"
      labelledBy={titleId}
      describedBy={descriptionId}
      initialFocusRef={cancelRef}
      closeOnBackdrop={false}
      closeDisabled={busy}
      onClose={onClose}
    >
      <ModalHeader title={title} titleId={titleId} onClose={onClose} closeLabel={t("groupPins.closeDialog")} closeDisabled={busy} />
      <p id={descriptionId} className="group-pin-dialog-copy">
        {description}
      </p>
      {previewText && <PinPreview sender={previewSender} text={previewText} />}
      {dialog.error && (
        <div className="group-pins-error" role="alert">
          <Icon name="alert" />
          <div className="group-pins-error-copy">
            <span>{dialog.error.message}</span>
            {dialog.error.uncertain && (
              <button
                type="button"
                className="group-pins-error-action"
                disabled={busy || !connected}
                onClick={() => {
                  onClose();
                  onRefreshPins();
                }}
              >
                {t("groupPins.refreshPins")}
              </button>
            )}
          </div>
        </div>
      )}
      <div className="group-pin-dialog-actions">
        <button ref={cancelRef} type="button" className="secondary" disabled={busy} onClick={onClose}>
          {t("groupSettings.cancel")}
        </button>
        <button type="button" className="primary" disabled={busy || !canConfirm} onClick={onConfirm}>
          {confirmLabel}
        </button>
      </div>
    </Dialog>
  );
}
