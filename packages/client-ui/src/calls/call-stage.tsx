import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { createPortal } from "react-dom";
import type {
  CallConferenceInvitation,
  CallParticipant,
  CallVideoTrack,
} from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { ConversationAvatar, HubAvatar } from "../avatars.tsx";
import { t } from "../i18n.ts";
import {
  Button,
  Icon,
  Notice,
  NoticeAction,
  NoticeDescription,
  NoticeTitle,
} from "../ui.tsx";
import {
  canCallThread,
  formatCallDuration,
  isCancellableCall,
  isSelfParticipant,
  type CallController,
  type CallView,
} from "./call-controller.ts";
import {
  computePipDimensions,
  computePortraitStageFrame,
  computeSelfViewSize,
  conferenceGridColumns,
  cornerPosition,
  pipGripPlacement,
  readSavedCorner,
  readSavedPipWidth,
  remoteVideoAspect,
  saveCorner,
  savePipWidth,
  snapToNearestCorner,
  type CallCorner,
  type VideoDimensions,
} from "./call-layout.ts";
import {
  CallIncomingToast,
  CallPreviewPopover,
  GroupCallPickerModal,
  LocalVideoSurface,
  RemoteVideoCanvas,
} from "./call-modals.tsx";
import type { LocalVideoDimensions } from "./media-backend.ts";

function callErrorText(code: string): string {
  switch (code) {
    case "busy":
      return t("calls.errorBusy");
    case "already_claimed":
      return t("calls.errorAlreadyClaimed");
    case "offer_expired":
      return t("calls.errorOfferExpired");
    case "unsupported":
      return t("calls.errorUnsupported");
    case "microphone_unavailable":
      return t("calls.errorMicrophoneUnavailable");
    case "camera_unavailable":
      return t("calls.errorCameraUnavailable");
    case "output_device_failed":
      return t("calls.errorOutputDeviceFailed");
    case "outcome_unknown":
      return t("calls.noticeUncertain");
    default:
      return t("calls.errorGeneric", { code });
  }
}

function callStateLabel(call: CallView, elapsedSeconds: number): string {
  switch (call.state) {
    case "dialing":
      return t("calls.stateDialing");
    case "ringing":
      return t("calls.stateRinging");
    case "connecting":
      return t("calls.stateConnecting");
    case "connected":
      return formatCallDuration(elapsedSeconds);
    case "ending":
      return t("calls.stateEnding");
    case "uncertain":
      return t("calls.stateUncertain");
    default:
      return t("calls.stateEnded");
  }
}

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

/** Lightweight level meter bar used in the voice strip & device popover. */
function AudioLevelMeter({ level, label }: { level: number; label: string }) {
  const clamped = Math.max(0, Math.min(1, level));
  return (
    <span
      className="call-meter"
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(clamped * 100)}
    >
      <span className="call-meter-fill" style={{ width: `${Math.round(clamped * 100)}%` }} />
    </span>
  );
}

/** Compact docked voice strip shown above chat for voice-only calls. */
function VoiceCallStrip({
  connection,
  account,
  controller,
  call,
  peerName,
  peerId,
  elapsedSeconds,
}: {
  connection: Connection;
  account: string;
  controller: CallController;
  call: CallView;
  peerName: string;
  peerId: string | null;
  elapsedSeconds: number;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  return (
    <div className="call-voice-strip" role="region" aria-label={t("calls.activeVoiceCall")}>
      <div className="call-voice-strip-info">
        {peerId ? (
          <ConversationAvatar
            connection={connection}
            account={account}
            username={peerId}
            name={peerName}
          />
        ) : (
          <span className="call-voice-strip-icon">
            <Icon name="phone" />
          </span>
        )}
        <div className="call-voice-strip-copy">
          <strong>{peerName}</strong>
          <span className="call-voice-strip-status">
            <span className="call-live-dot" aria-hidden="true" />
            {callStateLabel(call, elapsedSeconds)}
          </span>
        </div>
        <div className="call-voice-strip-meters" aria-hidden="true">
          <AudioLevelMeter level={callState.levels.micLevel} label={t("calls.microphoneLevel")} />
          <AudioLevelMeter level={callState.levels.speakerLevel} label={t("calls.speakerLevel")} />
        </div>
      </div>
      <div className="call-voice-strip-controls">
        <Button
          icon={callState.localMuted ? "mic-off" : "mic"}
          label={callState.localMuted ? t("calls.unmute") : t("calls.mute")}
          className={callState.localMuted ? "call-ctrl-off" : ""}
          onClick={() => void controller.toggleMute()}
        />
        <Button
          icon={callState.speakerMuted ? "volume-off" : "volume"}
          label={callState.speakerMuted ? t("calls.unmuteSpeaker") : t("calls.muteSpeaker")}
          className={callState.speakerMuted ? "call-ctrl-off" : ""}
          onClick={() => controller.toggleSpeakerMuted()}
        />
        <Button
          icon="maximize"
          label={t("calls.expandCall")}
          onClick={() => controller.setPresentationMode("theater")}
        />
        <button
          type="button"
          className="call-strip-hangup"
          aria-label={isCancellableCall(call) ? t("calls.cancelCall") : t("calls.hangUp")}
          disabled={callState.actionPending}
          onClick={() => void controller.hangupOrCancel()}
        >
          <Icon name="phone-off" />
        </button>
      </div>
    </div>
  );
}

/** Floating popped-out video card: stays visible across chats, snaps to all 4 corners, and resizes cleanly. */
function CallPipCard({
  connection,
  account,
  controller,
  call,
  peerName,
  peerId,
  primaryVideoTrack,
  elapsedSeconds,
}: {
  connection: Connection;
  account: string;
  controller: CallController;
  call: CallView;
  peerName: string;
  peerId: string | null;
  primaryVideoTrack: CallVideoTrack | null;
  elapsedSeconds: number;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  const [viewport, setViewport] = useState(() => ({
    width: typeof window !== "undefined" ? window.innerWidth : 1280,
    height: typeof window !== "undefined" ? window.innerHeight : 800,
  }));
  const [remoteDims, setRemoteDims] = useState<VideoDimensions | null>(null);
  const [corner, setCorner] = useState<CallCorner>(() => readSavedCorner("pip", "br"));
  const [preferredWidthPortrait, setPreferredWidthPortrait] = useState<number | null>(() =>
    readSavedPipWidth(true),
  );
  const [preferredWidthLandscape, setPreferredWidthLandscape] = useState<number | null>(() =>
    readSavedPipWidth(false),
  );
  const [dragPos, setDragPos] = useState<{ left: number; top: number } | null>(null);
  const [resizing, setResizing] = useState(false);
  const [touchControlsOpen, setTouchControlsOpen] = useState(false);

  const hasRemoteFrame = Boolean(
    primaryVideoTrack && callState.remoteTrackFrames[primaryVideoTrack.id],
  );

  useEffect(() => {
    if (!hasRemoteFrame) setRemoteDims(null);
  }, [hasRemoteFrame, primaryVideoTrack?.id]);

  useEffect(() => {
    const onResize = () => {
      setViewport({ width: window.innerWidth, height: window.innerHeight });
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  const aspectInfo = remoteVideoAspect(hasRemoteFrame ? remoteDims : null);
  const preferredWidth = aspectInfo.isPortrait ? preferredWidthPortrait : preferredWidthLandscape;
  const dims = computePipDimensions(
    preferredWidth,
    hasRemoteFrame ? remoteDims : null,
    viewport.width,
    viewport.height,
  );
  const insets =
    viewport.width <= 720
      ? { top: 76, right: 12, bottom: 132, left: 68 }
      : { top: 82, right: 18, bottom: 136, left: 88 };
  const snapped = cornerPosition(
    corner,
    dims.width,
    dims.height,
    viewport.width,
    viewport.height,
    insets,
  );
  const left = dragPos?.left ?? snapped.left;
  const top = dragPos?.top ?? snapped.top;
  const grip = pipGripPlacement(corner);
  const badgeOnLeft = !(grip.vertical === "top" && grip.horizontal === "left");

  const dragRef = useRef<{
    id: number;
    offsetX: number;
    offsetY: number;
    moved: boolean;
    pointerType: string;
    latestLeft: number;
    latestTop: number;
  } | null>(null);

  const resizeRef = useRef<{
    id: number;
    startX: number;
    startWidth: number;
    isPortrait: boolean;
    isRight: boolean;
  } | null>(null);

  const onCardPointerDown = (event: ReactPointerEvent<HTMLElement>) => {
    const target = event.target as Element;
    if (target.closest("button") || target.closest(".call-pip-resize-grip")) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const rect = event.currentTarget.getBoundingClientRect();
    dragRef.current = {
      id: event.pointerId,
      offsetX: event.clientX - rect.left,
      offsetY: event.clientY - rect.top,
      moved: false,
      pointerType: event.pointerType,
      latestLeft: rect.left,
      latestTop: rect.top,
    };
  };

  const onCardPointerMove = (event: ReactPointerEvent<HTMLElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    const nextLeft = Math.max(
      8,
      Math.min(viewport.width - dims.width - 8, event.clientX - drag.offsetX),
    );
    const nextTop = Math.max(
      8,
      Math.min(viewport.height - dims.height - 8, event.clientY - drag.offsetY),
    );
    if (!drag.moved && Math.hypot(nextLeft - drag.latestLeft, nextTop - drag.latestTop) > 4) {
      drag.moved = true;
    }
    if (drag.moved) {
      drag.latestLeft = nextLeft;
      drag.latestTop = nextTop;
      setDragPos({ left: Math.round(nextLeft), top: Math.round(nextTop) });
    }
  };

  const endCardDrag = (event: ReactPointerEvent<HTMLElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    dragRef.current = null;
    if (drag.moved) {
      const nextCorner = snapToNearestCorner(
        drag.latestLeft + dims.width / 2,
        drag.latestTop + dims.height / 2,
        viewport.width,
        viewport.height,
      );
      setCorner(nextCorner);
      saveCorner("pip", nextCorner);
    } else if (drag.pointerType === "touch") {
      setTouchControlsOpen((v) => !v);
    }
    setDragPos(null);
  };

  const applyPipWidth = useCallback(
    (nextRaw: number, isPortrait: boolean) => {
      const bounded = computePipDimensions(
        nextRaw,
        hasRemoteFrame ? remoteDims : null,
        viewport.width,
        viewport.height,
      );
      if (isPortrait) setPreferredWidthPortrait(bounded.width);
      else setPreferredWidthLandscape(bounded.width);
      savePipWidth(isPortrait, bounded.width);
    },
    [hasRemoteFrame, remoteDims, viewport.width, viewport.height],
  );

  const onResizePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.stopPropagation();
    event.currentTarget.setPointerCapture(event.pointerId);
    setResizing(true);
    resizeRef.current = {
      id: event.pointerId,
      startX: event.clientX,
      startWidth: dims.width,
      isPortrait: dims.isPortrait,
      isRight: corner.endsWith("r"),
    };
  };

  const onResizePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const state = resizeRef.current;
    if (!state || state.id !== event.pointerId) return;
    const dx = state.isRight ? state.startX - event.clientX : event.clientX - state.startX;
    applyPipWidth(state.startWidth + dx, state.isPortrait);
  };

  const endResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (resizeRef.current?.id === event.pointerId) {
      resizeRef.current = null;
      setResizing(false);
    }
  };

  const onResizeKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === "ArrowUp" || event.key === "ArrowRight") {
      event.preventDefault();
      applyPipWidth(dims.width + 24, dims.isPortrait);
    } else if (event.key === "ArrowDown" || event.key === "ArrowLeft") {
      event.preventDefault();
      applyPipWidth(dims.width - 24, dims.isPortrait);
    }
  };

  const gripStyle: CSSProperties = {
    [grip.horizontal]: 0,
    [grip.vertical]: 0,
    cursor: grip.cursor,
  };

  return createPortal(
    <aside
      tabIndex={-1}
      className={`call-pip-card ${dragPos ? "is-dragging" : ""} ${resizing ? "is-resizing" : ""} ${touchControlsOpen ? "show-controls" : ""} ${dims.width < 176 ? "is-compact" : ""} ${grip.vertical === "bottom" ? "has-bottom-grip" : ""}`}
      role="region"
      aria-label={t("calls.pipLabel", { name: peerName })}
      style={{
        left: `${left}px`,
        top: `${top}px`,
        width: `${dims.width}px`,
        height: `${dims.height}px`,
      }}
      onPointerDown={onCardPointerDown}
      onPointerMove={onCardPointerMove}
      onPointerUp={endCardDrag}
      onPointerCancel={endCardDrag}
      onLostPointerCapture={() => {
        dragRef.current = null;
        setDragPos(null);
      }}
    >
      <div
        className="call-pip-stage"
        onDoubleClick={() => controller.setPresentationMode("theater")}
      >
        {primaryVideoTrack && hasRemoteFrame ? (
          <RemoteVideoCanvas
            controller={controller}
            trackId={primaryVideoTrack.id}
            label={peerName}
            onDimensionsChange={setRemoteDims}
          />
        ) : (
          <div className="call-pip-fallback">
            {peerId ? (
              <ConversationAvatar
                connection={connection}
                account={account}
                username={peerId}
                name={peerName}
              />
            ) : (
              <Icon name={call.callType === "video" ? "video" : "phone"} />
            )}
            <span>{peerName}</span>
          </div>
        )}

        <div
          className={`call-pip-resize-grip corner-${grip.vertical}-${grip.horizontal}`}
          role="slider"
          tabIndex={0}
          aria-label={t("calls.resizePopOut")}
          aria-valuemin={dims.minWidth}
          aria-valuemax={dims.maxWidth}
          aria-valuenow={dims.width}
          title={t("calls.resizePopOut")}
          style={gripStyle}
          onPointerDown={onResizePointerDown}
          onPointerMove={onResizePointerMove}
          onPointerUp={endResize}
          onPointerCancel={endResize}
          onLostPointerCapture={() => {
            resizeRef.current = null;
            setResizing(false);
          }}
          onKeyDown={onResizeKeyDown}
        >
          <svg
            width="11"
            height="11"
            viewBox="0 0 12 12"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.6"
            strokeLinecap="round"
            aria-hidden="true"
            style={{ transform: `rotate(${grip.rotationDeg}deg)` }}
          >
            <path d="M2 7V2h5M2 2l5 5" />
          </svg>
        </div>

        <div className={`call-pip-badge ${badgeOnLeft ? "is-left" : "is-right"}`}>
          <span className="call-live-dot" aria-hidden="true" />
          <span className="call-pip-badge-name">{peerName}</span>
          <span>·</span>
          <span>{callStateLabel(call, elapsedSeconds)}</span>
        </div>

        {resizing && (
          <div className="call-pip-size-tag" aria-hidden="true">
            {dims.width} × {dims.height}
          </div>
        )}

        <div className="call-pip-hover-bar">
          <button
            type="button"
            className={`call-pip-btn ${callState.localMuted ? "is-off" : ""}`}
            aria-label={callState.localMuted ? t("calls.unmute") : t("calls.mute")}
            title={callState.localMuted ? t("calls.unmute") : t("calls.mute")}
            aria-pressed={callState.localMuted}
            onClick={() => void controller.toggleMute()}
          >
            <Icon name={callState.localMuted ? "mic-off" : "mic"} />
          </button>
          {call.callType === "video" && (
            <button
              type="button"
              className={`call-pip-btn ${!callState.localCamera ? "is-off" : ""}`}
              aria-label={callState.localCamera ? t("calls.cameraOn") : t("calls.cameraOff")}
              title={callState.localCamera ? t("calls.cameraOn") : t("calls.cameraOff")}
              aria-pressed={callState.localCamera}
              disabled={
                !(
                  call.ownedByThisClient &&
                  (call.state === "connected" ||
                    call.state === "dialing" ||
                    call.state === "ringing" ||
                    call.state === "connecting")
                )
              }
              onClick={() => void controller.toggleCamera()}
            >
              <Icon name={callState.localCamera ? "video" : "video-off"} />
            </button>
          )}
          <button
            type="button"
            className="call-pip-btn"
            aria-label={t("calls.expandCall")}
            title={t("calls.expandCall")}
            onClick={() => controller.setPresentationMode("theater")}
          >
            <Icon name="maximize" />
          </button>
          <button
            type="button"
            className="call-pip-btn is-hangup"
            aria-label={isCancellableCall(call) ? t("calls.cancelCall") : t("calls.hangUp")}
            title={isCancellableCall(call) ? t("calls.cancelCall") : t("calls.hangUp")}
            disabled={callState.actionPending}
            onClick={() => void controller.hangupOrCancel()}
          >
            <Icon name="phone-off" />
          </button>
        </div>
      </div>
    </aside>,
    document.body,
  );
}

/** Full-app non-modal Call Stage (replaces the fixed popup dialog) + seamless OS Fullscreen. */
export function CallStage({
  connection,
  account,
  controller,
  call,
  peerName,
  peerId,
  resolveName,
  splitChatOpen,
  canOpenChat,
  chatUnread,
  onToggleSplitChat,
  onCloseSplitChat,
  onOpenInvite,
}: {
  connection: Connection;
  account: string;
  controller: CallController;
  call: CallView;
  peerName: string;
  peerId: string | null;
  resolveName: (id: string) => string;
  splitChatOpen: boolean;
  canOpenChat: boolean;
  chatUnread: boolean;
  onToggleSplitChat: () => void;
  onCloseSplitChat: () => void;
  onOpenInvite: () => void;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  const sessionState = useSyncExternalStore(
    connection.session.subscribe,
    connection.session.snapshot,
  );

  const stageRef = useRef<HTMLElement>(null);
  const selfViewRef = useRef<HTMLDivElement>(null);
  const ambientCanvasRef = useRef<HTMLCanvasElement>(null);
  const devicesAnchorRef = useRef<HTMLDivElement>(null);
  const devicesPopoverRef = useRef<HTMLDivElement>(null);
  const rosterAnchorRef = useRef<HTMLDivElement>(null);
  const rosterPopoverRef = useRef<HTMLDivElement>(null);
  const idleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const ownedBrowserFsRef = useRef(false);
  const fsDesiredRef = useRef(false);
  const fsRequestSeqRef = useRef(0);

  const [devicesOpen, setDevicesOpen] = useState(false);
  const [devicesPopoverStyle, setDevicesPopoverStyle] = useState<CSSProperties | null>(null);
  const [rosterOpen, setRosterOpen] = useState(false);
  const [rosterPopoverStyle, setRosterPopoverStyle] = useState<CSSProperties | null>(null);
  const [chromeHidden, setChromeHidden] = useState(false);
  const [remoteDims, setRemoteDims] = useState<VideoDimensions | null>(null);
  const [stageSize, setStageSize] = useState({ width: 960, height: 700 });
  const [selfCorner, setSelfCorner] = useState<CallCorner>(() => readSavedCorner("self", "br"));
  const [selfDragPos, setSelfDragPos] = useState<{ left: number; top: number } | null>(null);
  const [selfHidden, setSelfHidden] = useState(false);

  const isFullscreen = callState.presentationMode === "fullscreen";
  const isConference = call.kind === "conference";
  const isPreConnected =
    call.state === "dialing" || call.state === "ringing" || call.state === "connecting";
  const isPreConnectedVideo = !isConference && call.callType === "video" && isPreConnected;
  const canToggleCamera =
    call.ownedByThisClient && (call.state === "connected" || isPreConnected);

  const popOutMode = call.callType === "voice" && !isConference ? "strip" : "pip";

  // Track stage container size so corner-snapped self-view & conference grid respond smoothly to Split Chat & window resizes.
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const measure = () => {
      setStageSize({ width: el.clientWidth || 960, height: el.clientHeight || 700 });
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // Move keyboard focus into the full-app stage on mount and restore it cleanly on pop-out or hang-up.
  useEffect(() => {
    const previousFocus =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    stageRef.current?.focus({ preventScroll: true });
    return () => {
      queueMicrotask(() => {
        const active = document.activeElement;
        if (active && active !== document.body && active !== document.documentElement) {
          return;
        }
        const popoutTarget = document.querySelector<HTMLElement>(
          ".call-return-chip, .call-pip-card, .call-voice-strip button",
        );
        if (popoutTarget) {
          popoutTarget.focus({ preventScroll: true });
        } else if (previousFocus?.isConnected && previousFocus.offsetParent !== null) {
          previousFocus.focus({ preventScroll: true });
        }
      });
    };
  }, []);

  // Sync browser Fullscreen API on documentElement (so portaled modals stay above) + native Tauri host fallback.
  useEffect(() => {
    const root = document.documentElement;
    fsDesiredRef.current = isFullscreen;
    const seq = ++fsRequestSeqRef.current;
    if (isFullscreen) {
      if (document.fullscreenElement !== root) {
        if (typeof root.requestFullscreen === "function") {
          void root
            .requestFullscreen()
            .then(() => {
              if (fsDesiredRef.current) {
                if (document.fullscreenElement === root) {
                  ownedBrowserFsRef.current = true;
                }
              } else if (document.fullscreenElement === root) {
                ownedBrowserFsRef.current = false;
                void document.exitFullscreen?.().catch(() => {});
              }
            })
            .catch(() => {
              if (seq !== fsRequestSeqRef.current || !fsDesiredRef.current) return;
              if (document.fullscreenElement === root) {
                ownedBrowserFsRef.current = true;
                return;
              }
              ownedBrowserFsRef.current = false;
              void controller.requestHostFullscreen(true);
            });
        } else {
          void controller.requestHostFullscreen(true);
        }
      }
    } else {
      if (ownedBrowserFsRef.current && document.fullscreenElement === root) {
        ownedBrowserFsRef.current = false;
        void document.exitFullscreen?.().catch(() => {});
      }
      void controller.requestHostFullscreen(false);
      setChromeHidden(false);
    }
  }, [isFullscreen, controller]);

  useEffect(() => {
    return () => {
      fsDesiredRef.current = false;
      fsRequestSeqRef.current += 1;
      if (ownedBrowserFsRef.current && document.fullscreenElement === document.documentElement) {
        ownedBrowserFsRef.current = false;
        void document.exitFullscreen?.().catch(() => {});
      }
      void controller.requestHostFullscreen(false);
    };
  }, [controller]);

  useEffect(() => {
    const onFsChange = () => {
      if (!document.fullscreenElement) {
        ownedBrowserFsRef.current = false;
        if (controller.snapshot().presentationMode === "fullscreen") {
          controller.setPresentationMode("theater");
        }
      }
    };
    document.addEventListener("fullscreenchange", onFsChange);
    return () => document.removeEventListener("fullscreenchange", onFsChange);
  }, [controller]);

  // 3 s idle auto-hide chrome in True Fullscreen.
  const wakeChrome = useCallback(() => {
    setChromeHidden(false);
    if (idleTimerRef.current) clearTimeout(idleTimerRef.current);
    if (isFullscreen && !devicesOpen && !rosterOpen && !splitChatOpen) {
      idleTimerRef.current = setTimeout(() => setChromeHidden(true), 3000);
    }
  }, [isFullscreen, devicesOpen, rosterOpen, splitChatOpen]);

  useEffect(() => {
    wakeChrome();
    return () => {
      if (idleTimerRef.current) clearTimeout(idleTimerRef.current);
    };
  }, [wakeChrome]);

  // Anchor portaled Devices & Participants popovers to their buttons so they never clip inside mobile Split Chat.
  const updateDevicesPosition = useCallback(() => {
    const anchor = devicesAnchorRef.current?.getBoundingClientRect();
    if (!anchor) return;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const popWidth = Math.min(280, vw - 24);
    const left = Math.round(Math.max(12, Math.min(vw - popWidth - 12, anchor.left + anchor.width / 2 - popWidth / 2)));
    const openUp = anchor.top >= 260 || anchor.top >= vh - anchor.bottom;
    if (openUp) {
      setDevicesPopoverStyle({
        left: `${left}px`,
        bottom: `${Math.round(vh - anchor.top + 12)}px`,
        width: `${popWidth}px`,
        maxHeight: `${Math.max(140, Math.round(anchor.top - 24))}px`,
      });
    } else {
      setDevicesPopoverStyle({
        left: `${left}px`,
        top: `${Math.round(anchor.bottom + 12)}px`,
        width: `${popWidth}px`,
        maxHeight: `${Math.max(140, Math.round(vh - anchor.bottom - 24))}px`,
      });
    }
  }, []);

  const updateRosterPosition = useCallback(() => {
    const anchor = rosterAnchorRef.current?.getBoundingClientRect();
    if (!anchor) return;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const popWidth = Math.min(272, vw - 24);
    const left = Math.round(Math.max(12, Math.min(vw - popWidth - 12, anchor.right - popWidth)));
    setRosterPopoverStyle({
      left: `${left}px`,
      top: `${Math.round(anchor.bottom + 10)}px`,
      width: `${popWidth}px`,
      maxHeight: `${Math.max(140, Math.min(360, Math.round(vh - anchor.bottom - 24)))}px`,
    });
  }, []);

  useEffect(() => {
    if (!devicesOpen) {
      setDevicesPopoverStyle(null);
      return;
    }
    updateDevicesPosition();
    window.addEventListener("resize", updateDevicesPosition);
    return () => window.removeEventListener("resize", updateDevicesPosition);
  }, [devicesOpen, stageSize.width, stageSize.height, updateDevicesPosition]);

  useEffect(() => {
    if (!rosterOpen) {
      setRosterPopoverStyle(null);
      return;
    }
    updateRosterPosition();
    window.addEventListener("resize", updateRosterPosition);
    return () => window.removeEventListener("resize", updateRosterPosition);
  }, [rosterOpen, stageSize.width, stageSize.height, updateRosterPosition]);

  // Close anchored Devices / Participants popovers on outside click.
  useEffect(() => {
    if (!devicesOpen && !rosterOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (
        devicesOpen &&
        !devicesAnchorRef.current?.contains(target) &&
        !devicesPopoverRef.current?.contains(target)
      ) {
        setDevicesOpen(false);
      }
      if (
        rosterOpen &&
        !rosterAnchorRef.current?.contains(target) &&
        !rosterPopoverRef.current?.contains(target)
      ) {
        setRosterOpen(false);
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [devicesOpen, rosterOpen]);

  const toggleFullscreen = useCallback(() => {
    controller.setPresentationMode(isFullscreen ? "theater" : "fullscreen");
  }, [controller, isFullscreen]);

  const popOut = useCallback(() => {
    setDevicesOpen(false);
    setRosterOpen(false);
    onCloseSplitChat();
    controller.setPresentationMode(popOutMode);
  }, [controller, onCloseSplitChat, popOutMode]);

  // Stage keyboard shortcuts (M, V, C, P, F, Esc step-down — never hangs up!).
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || event.isComposing) return;
      if (
        document.querySelector(
          'dialog[open], [role="dialog"][aria-modal="true"], .overlay-backdrop, [cmdk-dialog]',
        )
      ) {
        return;
      }
      const target = event.target as HTMLElement | null;
      if (
        event.key === "Escape" &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        target &&
        ((devicesOpen && devicesPopoverRef.current?.contains(target)) ||
          (rosterOpen && rosterPopoverRef.current?.contains(target)))
      ) {
        event.preventDefault();
        if (devicesOpen) {
          setDevicesOpen(false);
          devicesAnchorRef.current?.querySelector("button")?.focus({ preventScroll: true });
        } else if (rosterOpen) {
          setRosterOpen(false);
          rosterAnchorRef.current?.querySelector("button")?.focus({ preventScroll: true });
        }
        return;
      }
      const tag = target?.tagName;
      if (
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        target?.isContentEditable
      ) {
        return;
      }
      if (event.ctrlKey || event.metaKey || event.altKey) return;

      wakeChrome();
      const key = event.key.toLowerCase();
      if (event.key === "Escape") {
        if (
          target?.closest(".sticker-tray, details.message-menu[open]") ||
          document.querySelector(".sticker-tray, details.message-menu[open]")
        ) {
          return;
        }
        event.preventDefault();
        if (devicesOpen) {
          setDevicesOpen(false);
        } else if (rosterOpen) {
          setRosterOpen(false);
        } else if (isFullscreen) {
          controller.setPresentationMode("theater");
        } else if (splitChatOpen) {
          onCloseSplitChat();
        } else {
          popOut();
        }
      } else if (key === "f") {
        event.preventDefault();
        toggleFullscreen();
      } else if (key === "m") {
        event.preventDefault();
        void controller.toggleMute();
      } else if (key === "v" && call.callType === "video" && canToggleCamera) {
        event.preventDefault();
        void controller.toggleCamera();
      } else if (key === "c" && canOpenChat) {
        event.preventDefault();
        onToggleSplitChat();
      } else if (key === "p") {
        event.preventDefault();
        popOut();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    wakeChrome,
    devicesOpen,
    rosterOpen,
    isFullscreen,
    splitChatOpen,
    onCloseSplitChat,
    onToggleSplitChat,
    canOpenChat,
    popOut,
    toggleFullscreen,
    controller,
    call.callType,
    canToggleCamera,
  ]);

  const videoReceiveTracks = useMemo(
    () =>
      callState.tracks.filter(
        (tr): tr is CallVideoTrack => tr.media === "video" && tr.direction === "receive",
      ),
    [callState.tracks],
  );

  const audioTrackByParticipant = useMemo(() => {
    const map = new Map<string, number>();
    for (const tr of callState.tracks) {
      if (tr.media === "audio" && tr.direction === "receive" && tr.participantId) {
        map.set(tr.participantId, tr.id);
      }
    }
    return map;
  }, [callState.tracks]);

  const videoTrackByParticipant = useMemo(() => {
    const map = new Map<string, CallVideoTrack>();
    for (const tr of videoReceiveTracks) {
      if (tr.participantId) map.set(tr.participantId, tr);
    }
    return map;
  }, [videoReceiveTracks]);

  const ownUsername =
    sessionState.accounts.find((item) => item.id === account)?.ownUsername ?? null;
  const joinedParticipants: CallParticipant[] = useMemo(
    () => (call.participants ?? []).filter((p) => p.membership !== "left"),
    [call.participants],
  );
  const visibleParticipants = joinedParticipants.slice(0, 9);

  const singleRemoteVideo = !isConference ? videoReceiveTracks[0] ?? null : null;
  const hasSingleRemoteFrame = Boolean(
    singleRemoteVideo && callState.remoteTrackFrames[singleRemoteVideo.id],
  );
  useEffect(() => {
    if (!hasSingleRemoteFrame) setRemoteDims(null);
  }, [hasSingleRemoteFrame, singleRemoteVideo?.id]);

  const remoteAspect = remoteVideoAspect(hasSingleRemoteFrame ? remoteDims : null);

  const directRemoteState = useMemo(() => {
    if (isConference) {
      return {
        muted: undefined as boolean | undefined,
        cameraEnabled: undefined as boolean | undefined,
      };
    }
    let muted: boolean | undefined;
    let cameraEnabled: boolean | undefined;
    for (const item of call.controls ?? []) {
      if (item.control.kind === "microphone") muted = item.control.muted;
      else if (item.control.kind === "camera") cameraEnabled = item.control.enabled;
    }
    return { muted, cameraEnabled };
  }, [isConference, call.controls]);

  const [hasLocalJpeg, setHasLocalJpeg] = useState(false);
  const [localVideoDims, setLocalVideoDims] = useState<LocalVideoDimensions | null>(null);
  const latestLocalJpegRef = useRef<Uint8Array | null>(null);

  useEffect(() => {
    latestLocalJpegRef.current = null;
    setHasLocalJpeg(false);
    if (call.callType !== "video" || !callState.localCamera || callState.localStream) return;
    return controller.subscribeLocalJpeg((bytes) => {
      latestLocalJpegRef.current = bytes;
      setHasLocalJpeg(true);
    });
  }, [controller, call.callId, call.callType, callState.localCamera, callState.localStream]);

  const subscribeLocalJpeg = useCallback(
    (cb: (bytes: Uint8Array) => void) => {
      if (latestLocalJpegRef.current) cb(latestLocalJpegRef.current);
      return controller.subscribeLocalJpeg(cb);
    },
    [controller],
  );

  const showLocalVideo =
    call.callType === "video" &&
    callState.localCamera &&
    (Boolean(callState.localStream) || hasLocalJpeg);
  const showRingingFullStageSelfView = isPreConnectedVideo && showLocalVideo;
  const hasSelfTile =
    isConference &&
    visibleParticipants.some((participant) => isSelfParticipant(participant, ownUsername));
  const showCornerSelfView = showLocalVideo && !hasSelfTile && !showRingingFullStageSelfView;

  useEffect(() => {
    if (!showCornerSelfView) {
      setLocalVideoDims(null);
    }
  }, [showCornerSelfView]);

  // Self-view exact dimensions & corner-snapping coordinates inside stage (kept in sync with inline style).
  const selfSize = computeSelfViewSize(stageSize.width, stageSize.height, localVideoDims);
  const selfWidth = selfSize.width;
  const selfHeight = selfSize.height;
  const selfSnapped = cornerPosition(
    selfCorner,
    selfWidth,
    selfHeight,
    stageSize.width,
    stageSize.height,
    selfSize.isCompact
      ? { top: 52, right: 12, bottom: 68, left: 12 }
      : { top: 62, right: 16, bottom: 82, left: 16 },
  );
  const portraitFrame = remoteAspect.isPortrait
    ? computePortraitStageFrame(
        stageSize.width,
        stageSize.height,
        remoteAspect.ratio,
        stageSize.width <= 720 ? 10 : 18,
      )
    : null;

  const selfDragRef = useRef<{
    id: number;
    offsetX: number;
    offsetY: number;
    stageLeft: number;
    stageTop: number;
    latestLeft: number;
    latestTop: number;
    moved: boolean;
  } | null>(null);

  const onSelfPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if ((event.target as Element).closest("button")) return;
    const stageEl = stageRef.current;
    if (!stageEl) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const rect = event.currentTarget.getBoundingClientRect();
    const sRect = stageEl.getBoundingClientRect();
    selfDragRef.current = {
      id: event.pointerId,
      offsetX: event.clientX - rect.left,
      offsetY: event.clientY - rect.top,
      stageLeft: sRect.left,
      stageTop: sRect.top,
      latestLeft: rect.left - sRect.left,
      latestTop: rect.top - sRect.top,
      moved: false,
    };
  };

  const onSelfPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = selfDragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    const elW = selfViewRef.current?.offsetWidth ?? selfWidth;
    const elH = selfViewRef.current?.offsetHeight ?? selfHeight;
    const nextLeft = Math.max(
      10,
      Math.min(stageSize.width - elW - 10, event.clientX - drag.stageLeft - drag.offsetX),
    );
    const nextTop = Math.max(
      52,
      Math.min(stageSize.height - elH - 72, event.clientY - drag.stageTop - drag.offsetY),
    );
    if (!drag.moved && Math.hypot(nextLeft - drag.latestLeft, nextTop - drag.latestTop) > 4) {
      drag.moved = true;
    }
    if (drag.moved) {
      drag.latestLeft = nextLeft;
      drag.latestTop = nextTop;
      setSelfDragPos({ left: Math.round(nextLeft), top: Math.round(nextTop) });
    }
  };

  const endSelfDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = selfDragRef.current;
    if (!drag || drag.id !== event.pointerId) return;
    selfDragRef.current = null;
    if (drag.moved) {
      const elW = selfViewRef.current?.offsetWidth ?? selfWidth;
      const elH = selfViewRef.current?.offsetHeight ?? selfHeight;
      const next = snapToNearestCorner(
        drag.latestLeft + elW / 2,
        drag.latestTop + elH / 2,
        stageSize.width,
        stageSize.height,
      );
      setSelfCorner(next);
      saveCorner("self", next);
    }
    setSelfDragPos(null);
  };

  const confColumns = conferenceGridColumns(visibleParticipants.length || 1, stageSize.width);
  const micSpeaking = !callState.localMuted && callState.levels.micLevel > 0.06;
  const remoteSpeaking = !callState.speakerMuted && callState.levels.speakerLevel > 0.06;

  return (
    <section
      ref={stageRef}
      tabIndex={-1}
      className={`call-stage-surface ${isFullscreen ? "is-fullscreen" : ""} ${chromeHidden ? "chrome-hidden" : ""} ${isConference ? "is-conference" : "is-direct"}`}
      role="region"
      aria-label={t("calls.callDialogLabel", { name: peerName })}
      onPointerMove={wakeChrome}
      onPointerDown={wakeChrome}
    >
      {/* Main Media Canvas (fills 100% of stage; top/bottom chrome floats above subtle edge scrims) */}
      <div
        className="call-stage-canvas"
        onDoubleClick={(event) => {
          if ((event.target as Element).closest("button, input, select, .call-self-view")) return;
          toggleFullscreen();
        }}
      >
        {isConference ? (
          <div
            className="call-conference-grid"
            data-count={Math.min(9, Math.max(1, joinedParticipants.length || 1))}
            style={{ "--conf-cols": confColumns } as CSSProperties}
          >
            {joinedParticipants.length === 0 ? (
              <div className="call-tile call-tile-empty">
                <ConversationAvatar
                  connection={connection}
                  account={account}
                  username={call.groupId ?? peerId ?? ""}
                  name={peerName}
                />
                <strong>{peerName}</strong>
                <span>{callStateLabel(call, callState.elapsedSeconds)}</span>
              </div>
            ) : (
              visibleParticipants.map((participant) => {
                const isSelf = isSelfParticipant(participant, ownUsername);
                const label = resolveName(participant.contactId);
                const vTrack = !isSelf
                  ? videoTrackByParticipant.get(participant.participantId)
                  : undefined;
                const hasFrame = !!vTrack && !!callState.remoteTrackFrames[vTrack.id];
                const aTrackId = !isSelf
                  ? audioTrackByParticipant.get(participant.participantId)
                  : undefined;
                const level = isSelf
                  ? callState.localMuted
                    ? 0
                    : callState.levels.micLevel
                  : aTrackId
                    ? (callState.levels.trackLevels[aTrackId] ?? 0)
                    : 0;
                const speaking = level > 0.08;
                const micEnabled = isSelf
                  ? !callState.localMuted
                  : participant.microphoneEnabled;
                const cameraEnabled = isSelf
                  ? callState.localCamera
                  : participant.cameraEnabled;
                return (
                  <div
                    key={participant.participantId}
                    className={`call-tile ${isSelf ? "is-self" : ""} ${speaking ? "is-speaking" : ""}`}
                  >
                    {isSelf && showLocalVideo ? (
                      <LocalVideoSurface
                        stream={callState.localStream}
                        subscribeJpeg={subscribeLocalJpeg}
                        label={t("calls.selfView")}
                      />
                    ) : vTrack && hasFrame ? (
                      <RemoteVideoCanvas
                        controller={controller}
                        trackId={vTrack.id}
                        label={label}
                      />
                    ) : (
                      <div className="call-tile-avatar">
                        <HubAvatar
                          connection={connection}
                          account={account}
                          username={participant.contactId}
                          name={label}
                        />
                        {participant.membership === "invited" && (
                          <span className="call-tile-ringing">{t("calls.invited")}</span>
                        )}
                      </div>
                    )}
                    <div className="call-tile-footer">
                      <span className="call-tile-name">
                        {speaking && <span className="call-live-dot" aria-hidden="true" />}
                        {label}
                      </span>
                      <span className="call-tile-badges">
                        {micEnabled === false ? (
                          <span className="call-badge is-muted" title={t("calls.muted")}>
                            <Icon name="mic-off" />
                          </span>
                        ) : micEnabled === true ? (
                          <span className="call-badge" title={t("calls.microphoneOn")}>
                            <Icon name="mic" />
                          </span>
                        ) : (
                          <span
                            className="call-badge is-neutral"
                            title={t("calls.remoteStateUnknown")}
                          >
                            ·
                          </span>
                        )}
                        {call.callType === "video" && cameraEnabled === false && (
                          <span className="call-badge is-muted" title={t("calls.cameraOff")}>
                            <Icon name="video-off" />
                          </span>
                        )}
                      </span>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        ) : (
          <div
            className={`call-direct-stage ${showRingingFullStageSelfView ? "is-ringing-self-view" : ""}`}
          >
            {hasSingleRemoteFrame && (
              <div className="call-ambient-wrap" aria-hidden="true">
                <canvas
                  ref={ambientCanvasRef}
                  className="call-ambient-canvas"
                  width={32}
                  height={32}
                />
              </div>
            )}
            {singleRemoteVideo && hasSingleRemoteFrame ? (
              <div
                className={`call-direct-media ${remoteAspect.isPortrait ? "is-portrait" : "is-landscape"}`}
                style={
                  portraitFrame
                    ? { width: `${portraitFrame.width}px`, height: `${portraitFrame.height}px` }
                    : undefined
                }
              >
                <RemoteVideoCanvas
                  controller={controller}
                  trackId={singleRemoteVideo.id}
                  label={peerName}
                  className="call-remote-primary"
                  ambientCanvasRef={ambientCanvasRef}
                  onDimensionsChange={setRemoteDims}
                />
              </div>
            ) : showRingingFullStageSelfView ? (
              <>
                <LocalVideoSurface
                  stream={callState.localStream}
                  subscribeJpeg={subscribeLocalJpeg}
                  label={t("calls.selfView")}
                  className="call-ringing-self-view"
                />
                <div className="call-ringing-overlay">
                  {peerId ? (
                    <HubAvatar
                      connection={connection}
                      account={account}
                      username={peerId}
                      name={peerName}
                    />
                  ) : (
                    <Icon name="video" />
                  )}
                  <strong>{peerName}</strong>
                  <span>{callStateLabel(call, callState.elapsedSeconds)}</span>
                </div>
              </>
            ) : (
              <div
                className={`call-direct-placeholder ${remoteSpeaking ? "is-speaking" : ""}`}
              >
                <div className="call-placeholder-avatar-ring">
                  {peerId ? (
                    <HubAvatar
                      connection={connection}
                      account={account}
                      username={peerId}
                      name={peerName}
                    />
                  ) : (
                    <Icon name="phone" />
                  )}
                </div>
                <strong>{peerName}</strong>
                <span>{callStateLabel(call, callState.elapsedSeconds)}</span>
              </div>
            )}
            {(directRemoteState.muted === true || directRemoteState.cameraEnabled === false) && (
              <div className="call-direct-status-badges" aria-live="polite">
                {directRemoteState.muted === true && (
                  <span className="call-badge is-muted" title={t("calls.muted")}>
                    <Icon name="mic-off" />
                  </span>
                )}
                {call.callType === "video" && directRemoteState.cameraEnabled === false && (
                  <span className="call-badge is-muted" title={t("calls.cameraOff")}>
                    <Icon name="video-off" />
                  </span>
                )}
                <span>{peerName}</span>
              </div>
            )}
          </div>
        )}
      </div>

      {/* Subtle floating edge scrims */}
      <div className="call-stage-scrim-top" aria-hidden="true" />
      <div className="call-stage-scrim-bottom" aria-hidden="true" />

      {/* Floating Top Bar */}
      <header className="call-stage-topbar">
        <div className="call-stage-identity-group">
          <div className="call-stage-identity">
            {peerId && (
              <ConversationAvatar
                connection={connection}
                account={account}
                username={peerId}
                name={peerName}
              />
            )}
            <h2 className="call-stage-name">{peerName}</h2>
            <span className="call-stage-meta">
              <span className="call-live-dot" aria-hidden="true" />
              <span>{callStateLabel(call, callState.elapsedSeconds)}</span>
              {isConference && joinedParticipants.length > 0 && (
                <span>
                  {" · "}
                  {t("calls.participantCount", { count: joinedParticipants.length })}
                </span>
              )}
            </span>
          </div>
          {isPreConnectedVideo && callState.localCamera && (
            <span className="call-preview-status-pill" role="status">
              {t("calls.previewNotSentBadge")}
            </span>
          )}
        </div>

        <div className="call-stage-top-actions">
          {isConference && callState.capabilities.conferenceInvite && (
            <button
              type="button"
              className="call-glass-btn is-icon-only"
              aria-label={t("calls.invitePeople")}
              title={t("calls.invitePeople")}
              disabled={call.state !== "connected"}
              onClick={onOpenInvite}
            >
              <Icon name="user-plus" />
            </button>
          )}

          {isConference && (
            <div ref={rosterAnchorRef} className="call-popover-anchor">
              <button
                type="button"
                className={`call-glass-btn ${rosterOpen ? "is-active" : ""}`}
                aria-label={t("calls.participants")}
                title={t("calls.participants")}
                aria-expanded={rosterOpen}
                onClick={() => {
                  setDevicesOpen(false);
                  setRosterOpen((v) => !v);
                }}
              >
                <Icon name="people" />
                <span className="call-glass-count">
                  {Math.max(1, joinedParticipants.length)}
                </span>
              </button>
              {rosterOpen &&
                rosterPopoverStyle &&
                createPortal(
                  <div
                    ref={rosterPopoverRef}
                    className="call-roster-popover"
                    role="dialog"
                    aria-label={t("calls.participants")}
                    style={rosterPopoverStyle}
                  >
                    <div className="call-popover-head">
                      <strong>{t("calls.participants")}</strong>
                      <Button
                        icon="close"
                        label={t("calls.close")}
                        onClick={() => setRosterOpen(false)}
                      />
                    </div>
                    <ul className="call-roster-list">
                      <li className="call-roster-row">
                        <span>{t("calls.you")}</span>
                        <span className="call-roster-status">
                          {callState.localMuted ? t("calls.muted") : t("calls.microphoneOn")}
                        </span>
                      </li>
                      {joinedParticipants
                        .filter((p) => !isSelfParticipant(p, ownUsername))
                        .map((p) => (
                          <li key={p.participantId} className="call-roster-row">
                            <span>{resolveName(p.contactId)}</span>
                            <span className="call-roster-status">
                              {p.membership === "invited"
                                ? t("calls.invited")
                                : p.microphoneEnabled === false
                                  ? t("calls.muted")
                                  : p.microphoneEnabled === true
                                    ? t("calls.microphoneOn")
                                    : t("calls.joined")}
                            </span>
                          </li>
                        ))}
                    </ul>
                  </div>,
                  document.body,
                )}
            </div>
          )}

          {canOpenChat && (
            <button
              type="button"
              className={`call-glass-btn ${splitChatOpen ? "is-active" : ""}`}
              aria-label={t("calls.inCallChat")}
              aria-pressed={splitChatOpen}
              title={t("calls.inCallChat")}
              onClick={onToggleSplitChat}
            >
              <Icon name="message-square" />
              <span className="call-glass-label">{t("calls.inCallChat")}</span>
              {chatUnread && !splitChatOpen && (
                <span className="call-unread-pip" aria-hidden="true" />
              )}
            </button>
          )}

          <button
            type="button"
            className="call-glass-btn"
            aria-label={t("calls.popOut")}
            title={t("calls.popOut")}
            onClick={popOut}
          >
            <Icon name="pip" />
            <span className="call-glass-label">{t("calls.popOut")}</span>
          </button>

          <button
            type="button"
            className="call-glass-btn is-icon-only"
            aria-label={isFullscreen ? t("calls.exitFullscreen") : t("calls.enterFullscreen")}
            title={isFullscreen ? t("calls.exitFullscreen") : t("calls.enterFullscreen")}
            onClick={toggleFullscreen}
          >
            <Icon name={isFullscreen ? "minimize" : "maximize"} />
          </button>
        </div>
      </header>

      {/* Honest floating banners for 18:30 cap warning, media warnings, and invite results */}
      {(callState.capWarning ||
        callState.mediaWarning ||
        callState.lastError ||
        callState.invitationResults) && (
        <div className="call-stage-notices">
          {callState.capWarning && (
            <Notice tone="neutral">
              <NoticeTitle>{t("calls.capWarningTitle")}</NoticeTitle>
              <NoticeDescription>{t("calls.capWarningDescription")}</NoticeDescription>
            </Notice>
          )}
          {callState.mediaWarning && (
            <Notice tone="error">
              <NoticeDescription>{callErrorText(callState.mediaWarning)}</NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={() => controller.clearNotice()}>
                  {t("calls.dismiss")}
                </button>
              </NoticeAction>
            </Notice>
          )}
          {callState.lastError && (
            <Notice tone="error">
              <NoticeDescription>{callErrorText(callState.lastError)}</NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={() => controller.clearNotice()}>
                  {t("calls.dismiss")}
                </button>
              </NoticeAction>
            </Notice>
          )}
          {callState.invitationResults && (
            <Notice tone="neutral">
              <NoticeTitle>{t("calls.invitationResultsTitle")}</NoticeTitle>
              <NoticeDescription>
                {callState.invitationResults.results
                  .map(
                    (item) =>
                      `${resolveName(item.contactId)}: ${item.status}${item.verificationRequired ? ` (${t("calls.verificationRequired")})` : ""}`,
                  )
                  .join(" · ")}
              </NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={() => controller.clearNotice()}>
                  {t("calls.dismiss")}
                </button>
              </NoticeAction>
            </Notice>
          )}
        </div>
      )}

      {/* Draggable, corner-snapping, hideable self-view */}
      {showCornerSelfView && !selfHidden && (
        <div
          ref={selfViewRef}
          className={`call-self-view ${selfSize.isPortrait ? "is-portrait" : ""} ${selfSize.isCompact ? "is-compact" : ""} ${selfDragPos ? "is-dragging" : ""}`}
          style={{
            left: `${selfDragPos?.left ?? selfSnapped.left}px`,
            top: `${selfDragPos?.top ?? selfSnapped.top}px`,
            width: `${selfWidth}px`,
            height: `${selfHeight}px`,
          }}
          aria-label={t("calls.selfView")}
          onPointerDown={onSelfPointerDown}
          onPointerMove={onSelfPointerMove}
          onPointerUp={endSelfDrag}
          onPointerCancel={endSelfDrag}
          onLostPointerCapture={() => {
            selfDragRef.current = null;
            setSelfDragPos(null);
          }}
        >
          <LocalVideoSurface
            stream={callState.localStream}
            subscribeJpeg={subscribeLocalJpeg}
            label={t("calls.selfView")}
            onDimensionsChange={setLocalVideoDims}
          />
          <button
            type="button"
            className="call-self-hide"
            aria-label={t("calls.hideSelfView")}
            title={t("calls.hideSelfView")}
            onClick={() => setSelfHidden(true)}
          >
            <Icon name="close" />
          </button>
          <span className="call-self-label">
            {callState.localMuted ? `${t("calls.you")} · ${t("calls.muted")}` : t("calls.you")}
          </span>
        </div>
      )}

      {showCornerSelfView && selfHidden && (
        <button
          type="button"
          className="call-self-restore"
          onClick={() => setSelfHidden(false)}
        >
          <Icon name="eye" />
          <span>{t("calls.showSelfView")}</span>
        </button>
      )}

      {/* Floating Bottom Control Capsule */}
      <footer className="call-stage-dock-wrap">
        <div className="call-stage-dock" role="toolbar" aria-label={t("calls.callControls")}>
          <button
            type="button"
            className={`call-dock-btn ${callState.localMuted ? "is-off" : ""} ${micSpeaking ? "is-speaking" : ""}`}
            aria-label={callState.localMuted ? t("calls.unmute") : t("calls.mute")}
            title={callState.localMuted ? t("calls.unmute") : t("calls.mute")}
            aria-pressed={callState.localMuted}
            onClick={() => void controller.toggleMute()}
          >
            <Icon name={callState.localMuted ? "mic-off" : "mic"} />
          </button>

          {call.callType === "video" && (
            <button
              type="button"
              className={`call-dock-btn ${!callState.localCamera ? "is-off" : ""}`}
              aria-label={callState.localCamera ? t("calls.cameraOn") : t("calls.cameraOff")}
              aria-pressed={callState.localCamera}
              disabled={!canToggleCamera}
              title={
                !canToggleCamera && call.state !== "ending"
                  ? t("calls.cameraToggleWaitConnected")
                  : callState.localCamera
                    ? t("calls.cameraOn")
                    : t("calls.cameraOff")
              }
              onClick={() => void controller.toggleCamera()}
            >
              <Icon name={callState.localCamera ? "video" : "video-off"} />
            </button>
          )}

          <button
            type="button"
            className={`call-dock-btn ${callState.speakerMuted ? "is-off" : ""}`}
            aria-label={callState.speakerMuted ? t("calls.unmuteSpeaker") : t("calls.muteSpeaker")}
            title={callState.speakerMuted ? t("calls.speakerOff") : t("calls.speaker")}
            aria-pressed={callState.speakerMuted}
            onClick={() => controller.toggleSpeakerMuted()}
          >
            <Icon name={callState.speakerMuted ? "volume-off" : "volume"} />
          </button>

          <div ref={devicesAnchorRef} className="call-devices-anchor">
            <button
              type="button"
              className={`call-dock-btn ${devicesOpen ? "is-active" : ""}`}
              aria-label={t("calls.devices")}
              title={t("calls.devices")}
              aria-expanded={devicesOpen}
              onClick={() => {
                setRosterOpen(false);
                const next = !devicesOpen;
                setDevicesOpen(next);
                if (next) void controller.refreshDevices();
              }}
            >
              <Icon name="sliders" />
            </button>

            {devicesOpen &&
              devicesPopoverStyle &&
              createPortal(
                <div
                  ref={devicesPopoverRef}
                  className="call-devices-popover"
                  role="dialog"
                  aria-label={t("calls.audioVideoDevices")}
                  style={devicesPopoverStyle}
                >
                  <div className="call-device-meters">
                    <div>
                      <span>{t("calls.microphone")}</span>
                      <AudioLevelMeter
                        level={callState.levels.micLevel}
                        label={t("calls.microphoneLevel")}
                      />
                    </div>
                    <div>
                      <span>{t("calls.speaker")}</span>
                      <AudioLevelMeter
                        level={callState.levels.speakerLevel}
                        label={t("calls.speakerLevel")}
                      />
                    </div>
                  </div>
                  <label className="call-device-field">
                    <span>{t("calls.microphone")}</span>
                    <select
                      aria-label={t("calls.microphone")}
                      value={callState.selectedDevices.inputDeviceId ?? ""}
                      onChange={(e) =>
                        void controller.selectDevices({ inputDeviceId: e.target.value || undefined })
                      }
                    >
                      <option value="">{t("calls.systemDefault")}</option>
                      {callState.devices.audioInputs.map((d) => (
                        <option key={d.id} value={d.id}>
                          {d.label}
                        </option>
                      ))}
                    </select>
                  </label>
                  {callState.devices.supportsOutputSelection && (
                    <label className="call-device-field">
                      <span>{t("calls.speaker")}</span>
                      <select
                        aria-label={t("calls.speaker")}
                        value={callState.selectedDevices.outputDeviceId ?? ""}
                        onChange={(e) =>
                          void controller.selectDevices({
                            outputDeviceId: e.target.value || undefined,
                          })
                        }
                      >
                        <option value="">{t("calls.systemDefault")}</option>
                        {callState.devices.audioOutputs.map((d) => (
                          <option key={d.id} value={d.id}>
                            {d.label}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                  {call.callType === "video" && (
                    <label className="call-device-field">
                      <span>{t("calls.camera")}</span>
                      <select
                        aria-label={t("calls.camera")}
                        value={callState.selectedDevices.cameraDeviceId ?? ""}
                        onChange={(e) =>
                          void controller.selectDevices({
                            cameraDeviceId: e.target.value || undefined,
                          })
                        }
                      >
                        <option value="">{t("calls.systemDefault")}</option>
                        {callState.devices.videoInputs.map((d) => (
                          <option key={d.id} value={d.id}>
                            {d.label}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                </div>,
                document.body,
              )}
          </div>

          <span className="call-dock-sep" aria-hidden="true" />

          <button
            type="button"
            className="call-dock-hangup"
            aria-label={isCancellableCall(call) ? t("calls.cancelCall") : t("calls.hangUp")}
            title={isCancellableCall(call) ? t("calls.cancelCall") : t("calls.hangUp")}
            disabled={callState.actionPending}
            onClick={() => void controller.hangupOrCancel()}
          >
            <Icon name="phone-off" />
          </button>
        </div>
      </footer>
    </section>
  );
}

/**
 * Inline workspace banners placed directly below `.chat-header`: active group
 * conference join bar, passive observer banner, post-call uncertain notice,
 * and the docked voice strip for voice-only calls.
 */
export function CallInlineBanners({
  connection,
  account,
  controller,
  selectedThreadId,
  resolveName,
}: {
  connection: Connection;
  account: string;
  controller: CallController;
  selectedThreadId: string | null;
  resolveName: (id: string) => string;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  const ownedCall = callState.currentCall?.ownedByThisClient ? callState.currentCall : null;
  const passiveBusy =
    callState.availability.busy &&
    !callState.availability.ownedByThisClient &&
    !ownedCall &&
    !callState.currentOffer;
  const matchingInvitation =
    selectedThreadId && (!ownedCall || ownedCall.groupId !== selectedThreadId)
      ? callState.conferenceInvitations.find((inv) => inv.groupId === selectedThreadId) ?? null
      : null;

  const peerId = ownedCall?.groupId ?? callState.activePeerId;
  const peerName = peerId ? resolveName(peerId) : t("calls.activeCallFallback");

  const isStageOpen =
    !!ownedCall &&
    (callState.presentationMode === "theater" || callState.presentationMode === "fullscreen");

  return (
    <>
      {matchingInvitation && (
        <ConferenceJoinBar
          controller={controller}
          invitation={matchingInvitation}
          callerName={resolveName(matchingInvitation.callerId)}
        />
      )}

      {passiveBusy && (
        <div className="call-passive-banner">
          <Notice tone="neutral">
            <NoticeTitle>{t("calls.passiveBusyTitle")}</NoticeTitle>
            <NoticeDescription>{t("calls.passiveBusyDescription")}</NoticeDescription>
          </Notice>
        </div>
      )}

      {!isStageOpen && callState.capWarning && ownedCall && (
        <div className="call-passive-banner">
          <Notice tone="neutral">
            <NoticeTitle>{t("calls.capWarningTitle")}</NoticeTitle>
            <NoticeDescription>{t("calls.capWarningDescription")}</NoticeDescription>
          </Notice>
        </div>
      )}

      {!isStageOpen && (callState.mediaWarning || callState.lastError) && (
        <div className="call-passive-banner">
          <Notice tone="error">
            <NoticeDescription>
              {callErrorText(callState.mediaWarning ?? callState.lastError!)}
            </NoticeDescription>
            <NoticeAction>
              <button type="button" onClick={() => controller.clearNotice()}>
                {t("calls.dismiss")}
              </button>
            </NoticeAction>
          </Notice>
        </div>
      )}

      {callState.notice && !ownedCall && (
        <div className="call-passive-banner">
          <Notice tone={callState.notice.kind === "ended" ? "neutral" : "error"}>
            <NoticeTitle>
              {callState.notice.message === "disconnected"
                ? t("calls.noticeDisconnectedTitle")
                : t("calls.noticeUncertainTitle")}
            </NoticeTitle>
            <NoticeDescription>
              {callState.notice.message === "disconnected"
                ? t("calls.noticeDisconnectedDescription")
                : t("calls.noticeUncertain")}
            </NoticeDescription>
            <NoticeAction>
              <button type="button" onClick={() => controller.clearNotice()}>
                {t("calls.dismiss")}
              </button>
            </NoticeAction>
          </Notice>
        </div>
      )}

      {ownedCall && callState.presentationMode === "strip" && (
        <VoiceCallStrip
          connection={connection}
          account={account}
          controller={controller}
          call={ownedCall}
          peerName={peerName}
          peerId={peerId}
          elapsedSeconds={callState.elapsedSeconds}
        />
      )}
    </>
  );
}

/**
 * Portal/overlay call chrome mounted at the shell level so incoming offers,
 * floating popped-out video, and group pickers stay available across mobile
 * chat lists, contacts, and conversations.
 */
export function CallWorkspaceChrome({
  connection,
  account,
  controller,
  resolveName,
  groupPicker,
  onCloseGroupPicker,
  inviteOpen,
  onCloseInvite,
}: {
  connection: Connection;
  account: string;
  controller: CallController;
  resolveName: (id: string) => string;
  groupPicker: { groupId: string; groupName: string; callType: "voice" | "video" } | null;
  onCloseGroupPicker: () => void;
  inviteOpen: boolean;
  onCloseInvite: () => void;
}) {
  const callState = useSyncExternalStore(controller.subscribe, controller.snapshot);
  const ownedCall = callState.currentCall?.ownedByThisClient ? callState.currentCall : null;

  useEffect(() => {
    if (!ownedCall || ownedCall.kind !== "conference") {
      onCloseInvite();
    }
  }, [ownedCall?.callId, ownedCall?.kind, onCloseInvite]);

  const peerId = ownedCall?.groupId ?? callState.activePeerId;
  const peerName = peerId ? resolveName(peerId) : t("calls.activeCallFallback");

  const primaryVideoTrack = useMemo(
    () =>
      callState.tracks.find(
        (tr): tr is CallVideoTrack => tr.media === "video" && tr.direction === "receive",
      ) ?? null,
    [callState.tracks],
  );

  return (
    <>
      {ownedCall && callState.presentationMode === "pip" && (
        <CallPipCard
          connection={connection}
          account={account}
          controller={controller}
          call={ownedCall}
          peerName={peerName}
          peerId={peerId}
          primaryVideoTrack={primaryVideoTrack}
          elapsedSeconds={callState.elapsedSeconds}
        />
      )}

      <CallIncomingToast
        connection={connection}
        account={account}
        controller={controller}
        resolveName={resolveName}
      />

      {groupPicker && (
        <GroupCallPickerModal
          key={`start:${account}:${groupPicker.groupId}:${groupPicker.callType}`}
          connection={connection}
          account={account}
          groupId={groupPicker.groupId}
          groupName={groupPicker.groupName}
          mode="start"
          initialCallType={groupPicker.callType}
          allowVideo={callState.capabilities.conferenceVideo}
          busy={callState.availability.busy || callState.actionPending}
          onClose={onCloseGroupPicker}
          onSubmit={({ invitees, callType, muted, cameraEnabled }) => {
            onCloseGroupPicker();
            void controller.startConference(groupPicker.groupId, invitees, {
              callType,
              muted,
              cameraEnabled,
            });
          }}
        />
      )}

      {inviteOpen && ownedCall?.groupId && (
        <GroupCallPickerModal
          key={`invite:${account}:${ownedCall.callId}`}
          connection={connection}
          account={account}
          groupId={ownedCall.groupId}
          groupName={peerName}
          mode="invite"
          allowVideo={false}
          busy={callState.actionPending || ownedCall.state !== "connected"}
          excludeIds={(ownedCall.participants ?? [])
            .filter((p) => p.membership !== "left")
            .map((p) => p.contactId)}
          onClose={onCloseInvite}
          onSubmit={({ invitees }) => {
            onCloseInvite();
            void controller.inviteMembers(invitees);
          }}
        />
      )}
    </>
  );
}
