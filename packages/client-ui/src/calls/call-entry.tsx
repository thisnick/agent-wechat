import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CallConferenceInvitation } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { Button, Icon } from "../ui.tsx";
import { canCallThread, type CallController } from "./call-controller.ts";
import { callStateLabel } from "./call-labels.ts";
import { CallPreviewPopover } from "./call-modals.tsx";

/** Voice & Video buttons placed in `.chat-header` (or a live Return pill when a call is popped out). */
export function CallHeaderActions({
  controller,
  threadId,
  threadName,
  ownUsername,
  resolveName,
  onOpenGroupPicker,
}: {
  controller: CallController;
  threadId: string | null;
  threadName: string;
  ownUsername: string | null | undefined;
  resolveName?: (id: string) => string;
  onOpenGroupPicker: (callType: "voice" | "video") => void;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  const [previewOpen, setPreviewOpen] = useState(false);
  const videoTriggerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setPreviewOpen(false);
  }, [threadId]);

  const ownedCall = callState.currentCall?.ownedByThisClient ? callState.currentCall : null;
  if (ownedCall && callState.presentationMode === "pip") {
    const activePeerId = ownedCall.groupId ?? callState.activePeerId;
    const isSameThread = Boolean(threadId && activePeerId && threadId === activePeerId);
    const activeName = activePeerId
      ? (resolveName ? resolveName(activePeerId) : activePeerId)
      : t("calls.activeCallFallback");
    const status = callStateLabel(ownedCall, callState.elapsedSeconds);
    const chipText = isSameThread
      ? t("calls.returnToCallChip", { status })
      : t("calls.returnToPeerCallChip", { name: activeName, status });
    return (
      <div className="call-header-actions">
        <button
          type="button"
          className="call-return-chip"
          title={t("calls.expandCall")}
          onClick={() => controller.setPresentationMode("theater")}
        >
          <span className="call-live-dot" aria-hidden="true" />
          <span>{chipText}</span>
        </button>
      </div>
    );
  }

  const eligibility = canCallThread(threadId, ownUsername, callState.capabilities);
  if (!threadId || (!eligibility.voice && !eligibility.video)) {
    return null;
  }

  const busy = callState.availability.busy || callState.actionPending;
  const busyTitle = callState.availability.busy ? t("calls.busyTooltip") : undefined;

  return (
    <div className="call-header-actions">
      {eligibility.voice && (
        <Button
          icon="phone"
          label={eligibility.isGroup ? t("calls.startGroupVoiceCall") : t("calls.voiceCall")}
          title={busyTitle ?? (eligibility.isGroup ? t("calls.startGroupVoiceCall") : t("calls.voiceCall"))}
          disabled={busy}
          onClick={() => {
            if (eligibility.isGroup) {
              onOpenGroupPicker("voice");
            } else {
              void controller.dialDirect(threadId, { callType: "voice" });
            }
          }}
        />
      )}
      {eligibility.video && (
        <div ref={videoTriggerRef} className="call-video-trigger-wrap">
          <Button
            icon="video"
            label={eligibility.isGroup ? t("calls.startGroupVideoCall") : t("calls.videoCall")}
            title={busyTitle ?? (eligibility.isGroup ? t("calls.startGroupVideoCall") : t("calls.videoCall"))}
            disabled={busy}
            onClick={() => {
              if (eligibility.isGroup) {
                onOpenGroupPicker("video");
              } else if (callState.skipVideoPreview) {
                void controller.dialDirect(threadId, { callType: "video", cameraEnabled: true });
              } else {
                setPreviewOpen((v) => !v);
              }
            }}
          />
          {previewOpen && !eligibility.isGroup && (
            <CallPreviewPopover
              controller={controller}
              peerName={threadName}
              triggerRef={videoTriggerRef}
              onClose={() => setPreviewOpen(false)}
              onStart={({ muted, cameraEnabled }) => {
                setPreviewOpen(false);
                void controller.dialDirect(threadId, {
                  callType: "video",
                  muted,
                  cameraEnabled,
                });
              }}
            />
          )}
        </div>
      )}
    </div>
  );
}

/** Mirrored voice/video call actions inside the Conversation Details sidebar. */
export function CallDetailActions({
  controller,
  threadId,
  threadName,
  ownUsername,
  onOpenGroupPicker,
}: {
  controller: CallController;
  threadId: string;
  threadName?: string;
  ownUsername: string | null | undefined;
  onOpenGroupPicker: (callType: "voice" | "video") => void;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  const [previewOpen, setPreviewOpen] = useState(false);
  const triggerRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    setPreviewOpen(false);
  }, [threadId]);
  const eligibility = canCallThread(threadId, ownUsername, callState.capabilities);
  if (!eligibility.voice && !eligibility.video) return null;
  const busy = callState.availability.busy || callState.actionPending;

  return (
    <div className="detail-section call-detail-actions">
      <div className="section-head">{t("calls.sectionTitle")}</div>
      <div ref={triggerRef} className="call-detail-buttons call-video-trigger-wrap">
        {eligibility.voice && (
          <button
            type="button"
            className="secondary call-detail-btn"
            disabled={busy}
            title={busy ? t("calls.busyTooltip") : undefined}
            onClick={() =>
              eligibility.isGroup
                ? onOpenGroupPicker("voice")
                : void controller.dialDirect(threadId, { callType: "voice" })
            }
          >
            <Icon name="phone" />
            {t("calls.voiceCall")}
          </button>
        )}
        {eligibility.video && (
          <button
            type="button"
            className="secondary call-detail-btn"
            disabled={busy}
            title={busy ? t("calls.busyTooltip") : undefined}
            onClick={() => {
              if (eligibility.isGroup) {
                onOpenGroupPicker("video");
              } else if (callState.skipVideoPreview) {
                void controller.dialDirect(threadId, { callType: "video", cameraEnabled: true });
              } else {
                setPreviewOpen((v) => !v);
              }
            }}
          >
            <Icon name="video" />
            {t("calls.videoCall")}
          </button>
        )}
        {previewOpen && !eligibility.isGroup && (
          <CallPreviewPopover
            controller={controller}
            peerName={threadName ?? threadId}
            triggerRef={triggerRef}
            onClose={() => setPreviewOpen(false)}
            onStart={({ muted, cameraEnabled }) => {
              setPreviewOpen(false);
              void controller.dialDirect(threadId, {
                callType: "video",
                muted,
                cameraEnabled,
              });
            }}
          />
        )}
      </div>
    </div>
  );
}

/** Green join bar below `.chat-header` when a group has an active conference invitation. */
export function ConferenceJoinBar({
  controller,
  invitation,
  callerName,
}: {
  controller: CallController;
  invitation: CallConferenceInvitation;
  callerName: string;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  if (!callState.capabilities.conferenceJoin) return null;
  const busy = callState.availability.busy || callState.actionPending;
  return (
    <div className="call-conference-join-bar" role="region" aria-label={t("calls.activeGroupCall")}>
      <div className="call-conference-join-copy">
        <span className="call-live-dot" aria-hidden="true" />
        <strong>{t("calls.activeGroupCall")}</strong>
        <span>{t("calls.startedBy", { name: callerName })}</span>
      </div>
      <div className="call-conference-join-actions">
        <button
          type="button"
          className="call-join-btn"
          disabled={busy}
          onClick={() => void controller.joinConference(invitation, { cameraEnabled: false })}
        >
          <Icon name="phone" />
          {t("calls.joinAudio")}
        </button>
        {callState.capabilities.conferenceVideo && (
          <button
            type="button"
            className="call-join-btn call-join-video"
            disabled={busy}
            onClick={() => void controller.joinConference(invitation, { cameraEnabled: true })}
          >
            <Icon name="video" />
            {t("calls.joinVideo")}
          </button>
        )}
      </div>
    </div>
  );
}
