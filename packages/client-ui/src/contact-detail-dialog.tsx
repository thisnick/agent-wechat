import { useRef } from "react";
import type { NativeOperation } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import type { ShareCardTarget } from "./contact-card-helpers.ts";
import type { RequestSelection } from "./contact-requests.tsx";
import { ContactCard } from "./contact-card.tsx";
import { Dialog } from "./primitives/dialog.tsx";

export function ContactDetailDialog({
  connection,
  account,
  selection,
  close,
  changed,
  onSendOperation,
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
  onSendOperation?: (operation: Pick<NativeOperation, "id" | "state">) => void;
  open?: (id: string) => void;
  remove?: (contact: { id: string; displayName: string }) => void;
  review: (selection: RequestSelection) => void;
  onShareCard?: (target: ShareCardTarget) => void;
}) {
  const flushRef = useRef<() => void>(() => {});
  const title = "removeContact" in selection ? t("contactsUi.removeContact") : t("contactsUi.contactDetails");

  return (
    <Dialog
      className="contact-request-dialog contact-detail-dialog"
      size="md"
      label={title}
      onClose={() => {
        flushRef.current();
        close();
      }}
    >
      <ContactCard
        connection={connection}
        account={account}
        selection={selection}
        close={close}
        changed={changed}
        onSendOperation={onSendOperation}
        open={open}
        remove={remove}
        review={review}
        onShareCard={onShareCard}
        onFlushRef={(flush) => {
          flushRef.current = flush;
        }}
      />
    </Dialog>
  );
}
