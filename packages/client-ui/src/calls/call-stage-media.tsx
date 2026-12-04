import type { CSSProperties, Dispatch, RefObject, SetStateAction } from "react";
import type { CallParticipant, CallVideoTrack } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { ConversationAvatar, HubAvatar } from "../avatars.tsx";
import { t } from "../i18n.ts";
import { Icon } from "../ui.tsx";
import {
  isSelfParticipant,
  type CallController,
  type CallControllerState,
  type CallView,
} from "./call-controller.ts";
import { callStateLabel } from "./call-labels.ts";
import type { computePortraitStageFrame, remoteVideoAspect, VideoDimensions } from "./call-layout.ts";
import { LocalVideoSurface, RemoteVideoCanvas } from "./call-modals.tsx";

type SubscribeLocalJpeg = (listener: (bytes: Uint8Array) => void) => () => void;

/**
 * The tiles of a group call: one per joined participant, or a placeholder before anyone joins.
 * A render helper rather than a component, so the stage keeps the same element types when a
 * call switches between group and one-to-one.
 */
export function renderConferenceGrid({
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
}: {
  connection: Connection;
  account: string;
  controller: CallController;
  call: CallView;
  callState: CallControllerState;
  peerName: string;
  peerId: string | null;
  ownUsername: string | null;
  resolveName: (id: string) => string;
  joinedParticipants: CallParticipant[];
  visibleParticipants: CallParticipant[];
  confColumns: number;
  videoTrackByParticipant: Map<string, CallVideoTrack>;
  audioTrackByParticipant: Map<string, number>;
  showLocalVideo: boolean;
  subscribeLocalJpeg: SubscribeLocalJpeg;
}) {
  return (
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
  );
}

/**
 * The stage of a one-to-one call: the remote video, the caller's own preview while ringing, or a
 * placeholder. A render helper like `renderConferenceGrid`.
 */
export function renderDirectStage({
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
}: {
  connection: Connection;
  account: string;
  controller: CallController;
  call: CallView;
  callState: CallControllerState;
  peerName: string;
  peerId: string | null;
  singleRemoteVideo: CallVideoTrack | null;
  hasSingleRemoteFrame: boolean;
  remoteAspect: ReturnType<typeof remoteVideoAspect>;
  portraitFrame: ReturnType<typeof computePortraitStageFrame> | null;
  ambientCanvasRef: RefObject<HTMLCanvasElement | null>;
  setRemoteDims: Dispatch<SetStateAction<VideoDimensions | null>>;
  showRingingFullStageSelfView: boolean;
  subscribeLocalJpeg: SubscribeLocalJpeg;
  remoteSpeaking: boolean;
  directRemoteState: { muted: boolean | undefined; cameraEnabled: boolean | undefined };
}) {
  return (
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
  );
}
