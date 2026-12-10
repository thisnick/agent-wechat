import { useId, useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import type { ThreadFolding } from "./thread-folding.ts";
import { Icon, Notice, NoticeAction, NoticeDescription } from "./ui.tsx";

export function FoldFeedback({ model }: { model: ThreadFolding }) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  return (
    <>
      <span className="sr-only" role="status" aria-live="polite">
        {state.announcement}
      </span>
      {state.wecomUnpinRejected ? (
        <div className="fold-notice-wrap">
          <Notice tone="error">
            <NoticeDescription>{state.error}</NoticeDescription>
            <NoticeAction>
              <button type="button" disabled={state.busy} onClick={() => void model.check()}>
                {t("threadPinning.refresh")}
              </button>
            </NoticeAction>
          </Notice>
        </div>
      ) : (
        (state.uncertain || state.error) && (
          <div className="pin-feedback" role={state.error ? "alert" : undefined}>
            <span>{state.uncertain ? t("threadFold.couldntConfirm") : state.error}</span>
            <button type="button" className="text-button" disabled={state.busy} onClick={() => void model.check()}>
              {state.uncertain ? t("threadPinning.checkStatus") : t("threadPinning.refresh")}
            </button>
          </div>
        )
      )}
    </>
  );
}

export function ThreadFoldSwitch({ connection, account, threadId }: { connection: Connection; account: string; threadId: string }) {
  const model = connection.threadFolding(account, threadId);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const labelId = useId();
  if (!state.supported) return null;
  const known = state.folded !== null;
  const isGroup = threadId.endsWith("@chatroom");
  const label = isGroup ? t("threadFold.minimizeGroup") : t("threadFold.minimizeChat");
  const helpDescription = isGroup ? t("threadFold.muteGroupFirstToMinimize") : t("threadFold.muteChatFirstToMinimize");
  const savingLabel = state.targetFolded === false ? t("threadFold.removingFromMinimized") : t("threadFold.movingToMinimized");

  return (
    <div className="detail-section">
      <div className="pin-detail-setting fold-detail-setting">
        {state.muteRequired ? (
          <>
            <div className="fold-setting-label">
              <span id={labelId} className="fold-label-disabled">
                {label}
              </span>
              <InfoPopover label={t("threadFold.minimizeHelpLabel")} title={t("threadFold.muteRequiredTitle")} description={helpDescription} />
            </div>
            <button
              type="button"
              className="fold-toggle-btn"
              role="switch"
              aria-labelledby={labelId}
              aria-checked={false}
              aria-busy={state.busy}
              disabled
              onClick={() => void model.toggle()}
            >
              <span className="toggle-track" aria-hidden="true">
                <i />
              </span>
            </button>
          </>
        ) : known ? (
          <button
            type="button"
            className="group-toggle"
            role="switch"
            aria-label={label}
            aria-checked={state.folded === true}
            aria-busy={state.busy}
            disabled={state.disabled}
            onClick={() => void model.toggle()}
          >
            <span>{label}</span>
            <span className={`toggle-track ${state.folded ? "on" : ""}`} aria-hidden="true">
              <i />
            </span>
          </button>
        ) : (
          <button type="button" className="group-toggle" aria-label={t("threadFold.stateUnavailable")} aria-busy={state.busy} disabled>
            <span>{label}</span>
            <span className="toggle-track unknown" aria-hidden="true">
              <span>−</span>
            </span>
          </button>
        )}
        {!known && (
          <button
            type="button"
            className="icon-btn"
            aria-label={t("threadFold.refreshState")}
            title={t("threadFold.refreshState")}
            disabled={state.busy}
            onClick={() => void model.check()}
          >
            <Icon name="refresh" />
          </button>
        )}
      </div>
      {state.saving && (
        <div className="fold-saving-status">
          <span className="pin-spinner" aria-hidden="true" />
          <span>{savingLabel}</span>
        </div>
      )}
      <FoldFeedback model={model} />
    </div>
  );
}
