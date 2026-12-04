import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { createPortal } from "react-dom";
import type { CallVideoTrack } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { ConversationAvatar } from "../avatars.tsx";
import { t } from "../i18n.ts";
import { Button, Icon } from "../ui.tsx";
import { isCancellableCall, type CallController, type CallView } from "./call-controller.ts";
import { callStateLabel } from "./call-labels.ts";
import {
  computePipDimensions,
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
import { RemoteVideoCanvas } from "./call-modals.tsx";

/** Lightweight level meter bar used in the voice strip & device popover. */
export function AudioLevelMeter({ level, label }: { level: number; label: string }) {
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
export function VoiceCallStrip({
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
export function CallPipCard({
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
