import { isClawBotChat } from "@agent-wechat/shared";
import { ChevronRight, Star } from "lucide-react";
import { ConversationAvatar } from "./avatars.tsx";
import { CallDetailActions } from "./calls/call-entry.tsx";
import type { Connection } from "./connection.ts";
import type { ContactCardTarget } from "./contact-requests.tsx";
import { GroupSettings } from "./group-settings.tsx";
import { currentLanguage, t } from "./i18n.ts";
import { ThreadFoldSwitch } from "./thread-folding.tsx";
import { ThreadNotifications } from "./thread-notifications.tsx";
import { ThreadPinSwitch } from "./thread-pinning.tsx";
import { isWeComContact, isWeComGroupId, weComCompanyName } from "./wecom.ts";

/**
 * Conversation side panel (Option C1): thread-level controls ONLY.
 * - For 1:1 direct chats: a compact clickable identity header card opens the shared
 *   `ContactCard`, followed by Voice/Video call buttons and thread controls (Pin, Mute).
 * - For group chats: group header, call buttons, thread controls, and GroupSettings
 *   (clicking any member opens the exact same `ContactCard`).
 */
export function Details({
  connection,
  threadId,
  name,
  onOpenContact,
  onOpenGroupCallPicker,
}: {
  connection: Connection;
  threadId: string;
  name: string;
  onOpenContact: (contact: ContactCardTarget) => void;
  onOpenGroupCallPicker: (callType: "voice" | "video") => void;
}) {
  const state = connection.session.snapshot();
  const callController = state.account ? connection.calls(state.account) : null;
  const ownUsername = state.accounts.find((a) => a.id === state.account)?.ownUsername;
  const isGroup = threadId.endsWith("@chatroom") || isWeComGroupId(threadId);
  const isDirectPerson = !isGroup && !isClawBotChat(threadId) && threadId !== "filehelper" && threadId !== ownUsername;
  const contact = isDirectPerson ? state.contacts.find((c) => c.id === threadId) : undefined;
  const thread = state.threads.find((row) => row.id === threadId);
  const wecom = isDirectPerson && isWeComContact({ id: threadId, classification: contact?.classification ?? thread?.classification });
  const company = wecom
    ? weComCompanyName((contact?.classification ?? thread?.classification)?.openIm, currentLanguage(), t("contactsUi.wecomFallback"))
    : null;
  const identitySub =
    contact?.remark && contact?.nickname && contact.remark !== contact.nickname ? contact.nickname : contact?.alias || t("contactsUi.viewContactCard");

  return (
    <aside className="detail-panel" aria-label={t("main.conversationDetails")}>
      {isDirectPerson && state.account ? (
        <button
          type="button"
          className="detail-identity-card"
          aria-label={t("contactsUi.detailsFor", { name })}
          onClick={() => onOpenContact({ id: threadId, displayName: name, nickname: contact?.nickname, alias: contact?.alias })}
        >
          <ConversationAvatar connection={connection} account={state.account} username={threadId} name={name} members={thread?.avatarMembers} />
          <span className="detail-identity-copy">
            <span className="detail-identity-name">
              <strong>{name}</strong>
              {contact?.starred && <Star size={12} fill="currentColor" className="contact-row-star" aria-hidden="true" />}
              {company && <span className="wecom-company">@{company}</span>}
            </span>
            <span className="detail-identity-sub">{identitySub}</span>
          </span>
          <ChevronRight size={16} strokeWidth={1.8} className="detail-identity-chevron" aria-hidden="true" />
        </button>
      ) : (
        <div className="detail-profile">
          {state.account && (
            <ConversationAvatar connection={connection} account={state.account} username={threadId} name={name} members={thread?.avatarMembers} />
          )}
          <h3>{name}</h3>
          <p>{threadId === "filehelper" ? t("main.notesYourself") : isGroup ? t("main.groupConversation") : t("main.wechatContact")}</p>
        </div>
      )}
      {callController && (
        <CallDetailActions
          controller={callController}
          threadId={threadId}
          threadName={name}
          ownUsername={ownUsername}
          onOpenGroupPicker={onOpenGroupCallPicker}
        />
      )}
      {state.account && <ThreadPinSwitch key={`pin:${state.account}:${threadId}`} connection={connection} account={state.account} threadId={threadId} />}
      {state.account && <ThreadNotifications key={state.account + threadId} connection={connection} account={state.account} threadId={threadId} />}
      {state.account && <ThreadFoldSwitch key={`fold:${state.account}:${threadId}`} connection={connection} account={state.account} threadId={threadId} />}
      {state.account && isGroup && (
        <GroupSettings connection={connection} account={state.account} groupId={threadId} title={name} onOpenContact={onOpenContact} />
      )}
    </aside>
  );
}
