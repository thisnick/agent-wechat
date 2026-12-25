import { useSyncExternalStore } from "react";
import { t } from "./i18n.ts";
import type { ThreadUnread } from "./thread-unread.ts";

/** Inline feedback banner shown under a conversation row when marking unread/read fails or partially syncs. */
export function UnreadFeedback({ model }: { model: ThreadUnread }) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  return (
    <>
      <span className="sr-only" role="status" aria-live="polite">
        {state.announcement}
      </span>
      {state.error && (
        <div className="mark-unread-feedback" role="alert">
          <span>{state.error}</span>
          <span className="mark-unread-feedback-actions">
            {state.canRetry && (
              <button type="button" disabled={state.busy} onClick={() => void model.retry()}>
                {t("conversationRow.retry")}
              </button>
            )}
            <button type="button" disabled={state.busy} onClick={() => model.dismiss()}>
              {t("main.dismiss")}
            </button>
          </span>
        </div>
      )}
    </>
  );
}
