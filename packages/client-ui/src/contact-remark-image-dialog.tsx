import { useId } from "react";
import { t } from "./i18n.ts";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { Icon } from "./ui.tsx";
import "./contact-remark-image-dialog.css";

/**
 * Full-size viewer for a contact's private remark image. Uses the shared `<Dialog>`
 * primitive so it stacks cleanly above `ContactDetailDialog` in the browser top layer
 * and handles Escape/backdrop dismissal without closing the contact card behind it.
 */
export function ContactRemarkImageDialog({
  contactName,
  src,
  busy,
  disabled,
  onReplace,
  onRemove,
  onClose,
}: {
  contactName: string;
  src: string;
  busy: boolean;
  disabled: boolean;
  onReplace: () => void;
  onRemove: () => void;
  onClose: () => void;
}) {
  const titleId = useId();
  const title = contactName ? t("contactsUi.remarkImageDialogTitle", { name: contactName }) : t("contactsUi.remarkImageTitle");

  return (
    <Dialog size="lg" padded={false} labelledBy={titleId} className="contact-remark-image-dialog" closeDisabled={busy} onClose={onClose}>
      <ModalHeader
        titleId={titleId}
        title={title}
        closeLabel={t("contactsUi.close")}
        closeDisabled={busy}
        onClose={onClose}
        className="contact-remark-image-dialog-head"
      />
      <div className="contact-remark-image-dialog-stage">
        <img src={src} alt={t("contactsUi.remarkImageFullAlt", { name: contactName })} />
      </div>
      <div className="contact-remark-image-dialog-foot">
        <button type="button" className="contact-remark-image-btn" disabled={disabled || busy} onClick={onReplace}>
          <Icon name="image-plus" />
          <span>{t("contactsUi.replaceImage")}</span>
        </button>
        <button type="button" className="contact-remark-image-btn is-danger" disabled={disabled || busy} onClick={onRemove}>
          <Icon name="trash" />
          <span>{t("contactsUi.removeImage")}</span>
        </button>
      </div>
    </Dialog>
  );
}
