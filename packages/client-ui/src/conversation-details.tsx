import { ConversationAvatar } from "./avatars.tsx";
import { CallDetailActions } from "./calls/call-entry.tsx";
import type { Connection } from "./connection.ts";
import type { ShareCardTarget } from "./contact-card-helpers.ts";
import { ContactDetails } from "./contact-detail-dialog.tsx";
import type { ContactCardTarget } from "./contact-requests.tsx";
import { GroupSettings } from "./group-settings.tsx";
import { t } from "./i18n.ts";
import { ThreadNotifications } from "./thread-notifications.tsx";
import { ThreadPinSwitch } from "./thread-pinning.tsx";

export function Details({
  connection,
  threadId,
  name,
  onOpenContact,
  onOpenGroupCallPicker,
  onShareCard,
}: {
  connection: Connection;
  threadId: string;
  name: string;
  onOpenContact: (contact: ContactCardTarget) => void;
  onOpenGroupCallPicker: (callType: "voice" | "video") => void;
  onShareCard?: (target: ShareCardTarget) => void;
}) {
  const state = connection.session.snapshot();
  const callController = state.account ? connection.calls(state.account) : null;
  const ownUsername = state.accounts.find((a) => a.id === state.account)?.ownUsername;
  return (
    <aside
      className="detail-panel"
      aria-label={t("main.conversationDetails")}
    >
      <div className="detail-profile">
        <ConversationAvatar
          connection={connection}
          account={state.account!}
          username={threadId}
          name={name}
          members={
            state.threads.find((thread) => thread.id === threadId)
              ?.avatarMembers
          }
        />
        <h3>{name}</h3>
        <p>
          {threadId === "filehelper"
            ? t("main.notesYourself")
            : threadId.endsWith("@chatroom")
            ? t("main.groupConversation")
            : t("main.wechatContact")}
        </p>
      </div>
      {callController && (
        <CallDetailActions
          controller={callController}
          threadId={threadId}
          threadName={name}
          ownUsername={ownUsername}
          onOpenGroupPicker={onOpenGroupCallPicker}
        />
      )}
      <div className="detail-section">
        <div className="section-head">{t("main.conversation")}</div>
        <p className="peer-id" title={t("main.internalId")}>
          {threadId}
        </p>
      </div>
      {state.account && (
        <ThreadPinSwitch
          key={`pin:${state.account}:${threadId}`}
          connection={connection}
          account={state.account}
          threadId={threadId}
        />
      )}
      {state.account && (
        <ThreadNotifications
          key={state.account + threadId}
          connection={connection}
          account={state.account}
          threadId={threadId}
        />
      )}
      {state.account &&
        !threadId.endsWith("@chatroom") &&
        threadId !== "filehelper" &&
        threadId !== ownUsername &&
        state.contacts.some((c) => c.id === threadId) && (
          <ContactDetails
            connection={connection}
            account={state.account}
            id={threadId}
            name={name}
            onShareCard={onShareCard}
          />
        )}
      {state.account && threadId.endsWith("@chatroom") && (
        <GroupSettings
          connection={connection}
          account={state.account}
          groupId={threadId}
          title={name}
          onOpenContact={onOpenContact}
        />
      )}
    </aside>
  );
}
