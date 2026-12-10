import { useEffect, useRef } from "react";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import type { ShareCardTarget } from "./contact-card-helpers.ts";
import type { RequestSelection } from "./contact-requests.tsx";
import { ContactCard } from "./contact-card.tsx";

export function ContactDetailDialog({
  connection,
  account,
  selection,
  close,
  changed,
  open,
  remove,
  review,
  onShareCard,
}: {
  connection: Connection;
  account: string;
  selection: RequestSelection;
  close: () => void;
  changed: () => void;
  open?: (id: string) => void;
  remove?: (contact: { id: string; displayName: string }) => void;
  review: (selection: RequestSelection) => void;
  onShareCard?: (target: ShareCardTarget) => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const flushRef = useRef<() => void>(() => {});
  const title = "removeContact" in selection ? t("contactsUi.removeContact") : t("contactsUi.contactDetails");

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    dialog.showModal();
    return () => dialog.close();
  }, []);

  return (
    <dialog
      ref={ref}
      className="contact-request-dialog contact-detail-dialog"
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        flushRef.current();
        close();
      }}
      onClose={close}
    >
      <ContactCard
        connection={connection}
        account={account}
        selection={selection}
        close={close}
        changed={changed}
        open={open}
        remove={remove}
        review={review}
        onShareCard={onShareCard}
        onFlushRef={(flush) => {
          flushRef.current = flush;
        }}
      />
    </dialog>
  );
}
