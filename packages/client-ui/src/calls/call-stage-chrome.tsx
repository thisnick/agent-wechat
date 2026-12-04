import type { CSSProperties, Dispatch, RefObject, SetStateAction } from "react";
import { createPortal } from "react-dom";
import type { CallParticipant } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { ConversationAvatar } from "../avatars.tsx";
import { t } from "../i18n.ts";
import { Button, Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import {
  isCancellableCall,
  isSelfParticipant,
  type CallController,
  type CallControllerState,
  type CallView,
} from "./call-controller.ts";
import { callErrorText, callStateLabel } from "./call-labels.ts";
import { AudioLevelMeter } from "./call-popout.tsx";

/** The bar floating over the top of the call stage: who the call is with, and the invite, roster, chat, pop-out and full-screen buttons. */
export function CallStageTopbar({
  connection,
  account,
  call,
  callState,
  peerName,
  peerId,
  ownUsername,
  resolveName,
  isConference,
  isPreConnectedVideo,
  joinedParticipants,
  onOpenInvite,
  rosterAnchorRef,
  rosterPopoverRef,
  rosterOpen,
  rosterPopoverStyle,
  setRosterOpen,
  setDevicesOpen,
  canOpenChat,
  splitChatOpen,
  chatUnread,
  onToggleSplitChat,
  popOut,
  isFullscreen,
  toggleFullscreen,
}: {
  connection: Connection;
  account: string;
  call: CallView;
  callState: CallControllerState;
  peerName: string;
  peerId: string | null;
  ownUsername: string | null;
  resolveName: (id: string) => string;
  isConference: boolean;
  isPreConnectedVideo: boolean;
  joinedParticipants: CallParticipant[];
  onOpenInvite: () => void;
  rosterAnchorRef: RefObject<HTMLDivElement | null>;
  rosterPopoverRef: RefObject<HTMLDivElement | null>;
  rosterOpen: boolean;
  rosterPopoverStyle: CSSProperties | null;
  setRosterOpen: Dispatch<SetStateAction<boolean>>;
  setDevicesOpen: Dispatch<SetStateAction<boolean>>;
  canOpenChat: boolean;
  splitChatOpen: boolean;
  chatUnread: boolean;
  onToggleSplitChat: () => void;
  popOut: () => void;
  isFullscreen: boolean;
  toggleFullscreen: () => void;
}) {
  return (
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
  );
}

/** The notices floating over the call stage: the length warning, media and call errors, and invitation results. */
export function CallStageNotices({
  controller,
  callState,
  resolveName,
}: {
  controller: CallController;
  callState: CallControllerState;
  resolveName: (id: string) => string;
}) {
  if (
    !(
      callState.capWarning ||
      callState.mediaWarning ||
      callState.lastError ||
      callState.invitationResults
    )
  ) {
    return null;
  }
  return (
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
  );
}

/** The control capsule at the bottom of the call stage: microphone, camera, speaker, devices and hang up. */
export function CallStageDock({
  controller,
  call,
  callState,
  micSpeaking,
  canToggleCamera,
  devicesAnchorRef,
  devicesPopoverRef,
  devicesOpen,
  devicesPopoverStyle,
  setDevicesOpen,
  setRosterOpen,
}: {
  controller: CallController;
  call: CallView;
  callState: CallControllerState;
  micSpeaking: boolean;
  canToggleCamera: boolean;
  devicesAnchorRef: RefObject<HTMLDivElement | null>;
  devicesPopoverRef: RefObject<HTMLDivElement | null>;
  devicesOpen: boolean;
  devicesPopoverStyle: CSSProperties | null;
  setDevicesOpen: Dispatch<SetStateAction<boolean>>;
  setRosterOpen: Dispatch<SetStateAction<boolean>>;
}) {
  return (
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
  );
}
