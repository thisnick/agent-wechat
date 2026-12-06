import { useEffect, useState, useSyncExternalStore } from "react";
import type { NativeMessage } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import { canRecall } from "./message-recall.ts";
import { patRecallRemaining } from "./pats.ts";
import "./system-notice.css";
import "./pat.css";

/** A pat (拍一拍) as a centred grey line. Your own pat offers Recall for 120 s. */
export function PatLine({ message, connection, timestamp, dateTime }: { message: NativeMessage; connection: Connection; timestamp: string; dateTime: string }) {
  const [now, setNow] = useState(() => Date.now());
  const remaining = patRecallRemaining(message, now);
  useEffect(() => {
    if (!remaining) return;
    // Hide Recall once the window closes.
    const timer = setTimeout(() => setNow(Date.now()), remaining + 50);
    return () => clearTimeout(timer);
  }, [remaining]);
  return (
    <article className="message system-notice pat-line" data-message-id={message.id}>
      <span>{emojiText(message.body?.trim() || t("pats.patLine"))}</span>
      {remaining > 0 && canRecall(message) && <PatRecall message={message} connection={connection} />}
      <time className="message-time" dateTime={dateTime}>
        {timestamp}
      </time>
    </article>
  );
}

function PatRecall({ message, connection }: { message: NativeMessage; connection: Connection }) {
  const model = connection.messageRecall(message);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  return (
    <span className="recall-action">
      <button
        type="button"
        className="pat-recall"
        disabled={state.busy || (!!state.operation && !state.uncertain)}
        onClick={() => void (state.operation ? model.check() : model.recall())}
      >
        {state.busy ? t("messageActions.recalling") : state.uncertain ? t("messageActions.checkRecall") : t("messageActions.recall")}
      </button>
      {state.error && (
        <span className="recall-error" role="status">
          {state.error}
        </span>
      )}
    </span>
  );
}
