import type { CSSProperties, ReactNode } from "react";
import { t } from "./i18n.ts";
import { Avatar, Icon } from "./ui.tsx";

/** What a message that isn't in the conversation's history yet shows beside its bubble. */
export type PendingStatus =
  | { kind: "sending"; progress?: number; cancel?: () => void; cancelling?: boolean }
  | { kind: "sent"; at?: ReactNode }
  | { kind: "failed" }
  | { kind: "uncertain" };

/** A message being sent: quiet while it works, with words and buttons only when it doesn't. */
export function PendingMessage({
  status,
  note,
  actions,
  busy,
  children,
  ...data
}: {
  status: PendingStatus;
  note?: ReactNode;
  actions?: ReactNode;
  busy?: boolean;
  children: ReactNode;
  "data-send-state"?: string;
  "data-media-state"?: string;
}) {
  return (
    <article className="message own" aria-busy={busy} {...data}>
      <Avatar name={t("main.you")} />
      <div className="message-body">
        <div className="message-line">
          <div className="message-content">{children}</div>
          <PendingSlot status={status} />
        </div>
        {(note || actions) && (
          <div className={`pending-note ${status.kind}`} role="status">
            {note && <span>{note}</span>}
            {actions && <span className="pending-actions">{actions}</span>}
          </div>
        )}
      </div>
    </article>
  );
}

/** Sits where a sent message shows its time. */
function PendingSlot({ status }: { status: PendingStatus }) {
  if (status.kind === "sent")
    return status.at ? <span className="message-time">{status.at}</span> : null;
  if (status.kind !== "sending")
    return (
      <span
        className={`pending-mark ${status.kind}`}
        role="img"
        aria-label={status.kind === "failed" ? t("media.notSent") : t("main.couldnTConfirmSend")}
      >
        {status.kind === "failed" ? "!" : "?"}
      </span>
    );
  const { progress, cancel, cancelling } = status;
  const ring = (
    <span
      className={`pending-ring${progress === undefined ? " indeterminate" : ""}`}
      style={progress === undefined ? undefined : ({ "--progress": `${progress}%` } as CSSProperties)}
    >
      <span>{cancel && <Icon name="close" />}</span>
    </span>
  );
  const label = cancelling
    ? t("media.cancelling")
    : cancel
      ? t("media.cancel")
      : t("media.sending");
  return (
    <span className="pending-slot">
      <span
        className="sr-only"
        role="progressbar"
        aria-label={t("media.sending")}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={progress}
      />
      {/* Stays in place while a send can't be cancelled, so it keeps the focus. */}
      <button
        type="button"
        aria-label={label}
        title={cancel ? label : undefined}
        aria-disabled={!cancel || cancelling}
        onClick={cancelling ? undefined : cancel}
      >
        {ring}
      </button>
    </span>
  );
}
