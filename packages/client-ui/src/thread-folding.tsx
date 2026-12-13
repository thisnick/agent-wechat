import { useId, useRef, useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { InfoPopover, type InfoPopoverHandle } from "./info-popover.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { foldDisabledReasonText, type ThreadFolding } from "./thread-folding.ts";
import { Icon, Notice, NoticeAction, NoticeDescription } from "./ui.tsx";
import { isWeComGroupId } from "./wecom.ts";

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
  const muteModel = connection.threadMuting(account, threadId);
  const muteState = useSyncExternalStore(muteModel.subscribe, muteModel.snapshot);
  const labelId = useId();
  const reasonId = useId();
  const popoverRef = useRef<InfoPopoverHandle>(null);
  const switchRef = useRef<HTMLButtonElement>(null);
  if (state.disabledReason === "unsupported_chat") return null;
  const known = state.folded !== null;
  const isGroup = threadId.endsWith("@chatroom") || isWeComGroupId(threadId);
  const label = isGroup ? t("threadFold.minimizeGroup") : t("threadFold.minimizeChat");
  const savingLabel = state.targetFolded === false ? t("threadFold.removingFromMinimized") : t("threadFold.movingToMinimized");
  const reasonText = state.disabledReason ? foldDisabledReasonText(state.disabledReason, isGroup, state.saving ? savingLabel : undefined) : "";
  const canQuickMute = state.disabledReason === "mute_required" && muteState.supported && !muteState.disabled && muteState.muted === false;
  const canQuickRefresh = (state.disabledReason === "mute_unavailable" || state.disabledReason === "state_unavailable") && !state.busy;
  const hasPopoverAction = canQuickMute || canQuickRefresh;
  const handleSwitchBlur = (event: React.FocusEvent<HTMLButtonElement>) => {
    const nextTarget = event.relatedTarget as Node | null;
    if (popoverRef.current?.contains(nextTarget)) return;
    popoverRef.current?.close();
  };

  return (
    <div className="detail-section">
      <div className="pin-detail-setting fold-detail-setting">
        {state.disabled && state.disabledReason ? (
          <>
            <div className="fold-setting-label">
              <span id={labelId} className="fold-label-disabled">
                {label}
              </span>
              <InfoPopover popoverRef={popoverRef} ignoreOutsideRef={switchRef} interactive={hasPopoverAction} label={t("threadFold.minimizeHelpLabel")}>
                <span className="fold-popover-copy">{reasonText}</span>
                {canQuickMute && (
                  <button
                    type="button"
                    className="info-popover-action"
                    onClick={() => {
                      popoverRef.current?.close();
                      void muteModel.toggle();
                    }}
                  >
                    {t("threadFold.muteNow")}
                  </button>
                )}
                {canQuickRefresh && (
                  <button
                    type="button"
                    className="info-popover-action"
                    onClick={() => {
                      popoverRef.current?.close();
                      void model.check();
                    }}
                  >
                    {t("threadPinning.refresh")}
                  </button>
                )}
              </InfoPopover>
              <span id={reasonId} className="sr-only">
                {reasonText}
              </span>
            </div>
            {known && state.supported ? (
              <button
                ref={switchRef}
                type="button"
                className="fold-toggle-btn is-disabled"
                role="switch"
                aria-labelledby={labelId}
                aria-describedby={reasonId}
                aria-checked={state.folded === true}
                aria-disabled="true"
                aria-busy={state.busy}
                title={reasonText}
                onBlur={handleSwitchBlur}
                onClick={() => popoverRef.current?.toggle()}
              >
                <span className={`toggle-track ${state.folded ? "on" : ""}`} aria-hidden="true">
                  <i />
                </span>
              </button>
            ) : (
              <button
                ref={switchRef}
                type="button"
                className="fold-toggle-btn is-disabled"
                aria-labelledby={labelId}
                aria-describedby={reasonId}
                aria-disabled="true"
                aria-busy={state.busy}
                title={reasonText}
                onBlur={handleSwitchBlur}
                onClick={() => popoverRef.current?.toggle()}
              >
                <span className={`toggle-track ${state.supported ? "unknown" : ""}`} aria-hidden="true">
                  {state.supported ? <span>−</span> : <i />}
                </span>
              </button>
            )}
          </>
        ) : (
          <button
            type="button"
            className="group-toggle"
            role="switch"
            aria-label={label}
            aria-checked={state.folded === true}
            aria-busy={state.busy}
            onClick={() => void model.toggle()}
          >
            <span>{label}</span>
            <span className={`toggle-track ${state.folded ? "on" : ""}`} aria-hidden="true">
              <i />
            </span>
          </button>
        )}
        {state.supported && !known && (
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
          <Spinner size="xs" />
          <span>{savingLabel}</span>
        </div>
      )}
      <FoldFeedback model={model} />
    </div>
  );
}
