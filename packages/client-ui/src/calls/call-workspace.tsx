import { useEffect, useMemo, useSyncExternalStore } from "react";
import type { CallVideoTrack } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import type { CallController } from "./call-controller.ts";
import { ConferenceJoinBar } from "./call-entry.tsx";
import { callErrorText } from "./call-labels.ts";
import { CallIncomingToast, GroupCallPickerModal } from "./call-modals.tsx";
import { CallPipCard, VoiceCallStrip } from "./call-popout.tsx";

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
