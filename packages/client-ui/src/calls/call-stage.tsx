import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
} from "react";
import type { CallParticipant, CallVideoTrack } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { Icon } from "../ui.tsx";
import { isSelfParticipant, type CallController, type CallView } from "./call-controller.ts";
import {
  computePortraitStageFrame,
  computeSelfViewSize,
  conferenceGridColumns,
  cornerPosition,
  readSavedCorner,
  remoteVideoAspect,
  saveCorner,
  snapToNearestCorner,
  type CallCorner,
  type VideoDimensions,
} from "./call-layout.ts";
import { LocalVideoSurface } from "./call-modals.tsx";
import { CallStageDock, CallStageNotices, CallStageTopbar } from "./call-stage-chrome.tsx";
import { renderConferenceGrid, renderDirectStage } from "./call-stage-media.tsx";
import type { LocalVideoDimensions } from "./media-backend.ts";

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
        {isConference
          ? renderConferenceGrid({
              connection,
              account,
              controller,
              call,
              callState,
              peerName,
              peerId,
              ownUsername,
              resolveName,
              joinedParticipants,
              visibleParticipants,
              confColumns,
              videoTrackByParticipant,
              audioTrackByParticipant,
              showLocalVideo,
              subscribeLocalJpeg,
            })
          : renderDirectStage({
              connection,
              account,
              controller,
              call,
              callState,
              peerName,
              peerId,
              singleRemoteVideo,
              hasSingleRemoteFrame,
              remoteAspect,
              portraitFrame,
              ambientCanvasRef,
              setRemoteDims,
              showRingingFullStageSelfView,
              subscribeLocalJpeg,
              remoteSpeaking,
              directRemoteState,
            })}
      </div>

      {/* Subtle floating edge scrims */}
      <div className="call-stage-scrim-top" aria-hidden="true" />
      <div className="call-stage-scrim-bottom" aria-hidden="true" />

      {/* Floating Top Bar */}
      <CallStageTopbar
        connection={connection}
        account={account}
        call={call}
        callState={callState}
        peerName={peerName}
        peerId={peerId}
        ownUsername={ownUsername}
        resolveName={resolveName}
        isConference={isConference}
        isPreConnectedVideo={isPreConnectedVideo}
        joinedParticipants={joinedParticipants}
        onOpenInvite={onOpenInvite}
        rosterAnchorRef={rosterAnchorRef}
        rosterPopoverRef={rosterPopoverRef}
        rosterOpen={rosterOpen}
        rosterPopoverStyle={rosterPopoverStyle}
        setRosterOpen={setRosterOpen}
        setDevicesOpen={setDevicesOpen}
        canOpenChat={canOpenChat}
        splitChatOpen={splitChatOpen}
        chatUnread={chatUnread}
        onToggleSplitChat={onToggleSplitChat}
        popOut={popOut}
        isFullscreen={isFullscreen}
        toggleFullscreen={toggleFullscreen}
      />

      {/* Honest floating banners for 18:30 cap warning, media warnings, and invite results */}
      <CallStageNotices controller={controller} callState={callState} resolveName={resolveName} />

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
      <CallStageDock
        controller={controller}
        call={call}
        callState={callState}
        micSpeaking={micSpeaking}
        canToggleCamera={canToggleCamera}
        devicesAnchorRef={devicesAnchorRef}
        devicesPopoverRef={devicesPopoverRef}
        devicesOpen={devicesOpen}
        devicesPopoverStyle={devicesPopoverStyle}
        setDevicesOpen={setDevicesOpen}
        setRosterOpen={setRosterOpen}
      />
    </section>
  );
}
