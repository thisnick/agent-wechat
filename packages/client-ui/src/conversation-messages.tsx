import type { NativeThread } from "@agent-wechat/shared";
import type { RequestSelection } from "./contact-requests.tsx";
import { t } from "./i18n.ts";
import type { Connection } from "./connection.ts";
import type { Account, HubSession, SessionState } from "./session.ts";
import { Icon } from "./ui.tsx";
import { PendingAttachments } from "./media.tsx";
import { messageDate as date } from "./message-time.ts";
import type { ViewRoute } from "./routes.ts";
import type { useMessageSelection } from "./message-selection.ts";
import { ConversationScroll, ConversationItem } from "./conversation-scroll.tsx";
import { Message, MessageDate, Pending, SearchResults } from "./chat-message.tsx";

/** A conversation's messages, pending sends and media, or the results of finding in it. */
export function ConversationMessages({
  connection,
  session,
  state,
  account,
  view,
  find,
  inChat,
  setInChat,
  name,
  selectedThread,
  msgSelection,
  openMessageSenderCard,
  setRequestSelection,
}: {
  connection: Connection;
  session: HubSession;
  state: SessionState;
  account: Account | undefined;
  view: ViewRoute;
  find: boolean;
  inChat: string;
  setInChat: (text: string) => void;
  name: (id: string) => string;
  selectedThread: NativeThread | undefined;
  msgSelection: ReturnType<typeof useMessageSelection>;
  openMessageSenderCard: (senderId: string, groupId?: string) => void;
  setRequestSelection: (selection: RequestSelection) => void;
}) {
  return (
    <ConversationScroll
      key={`${state.account}:${state.selected}:${!!(
        find && inChat.trim()
      )}`}
      searching={!!(find && inChat.trim())}
      position={
        state.account && state.selected && view.name !== "message"
          ? {
              cache: connection.cache,
              account: state.account,
              thread: state.selected,
            }
          : undefined
      }
      history={{
        hasMore: !!state.nextMessages,
        loading: state.loading,
        load: () => session.older(),
      }}
      leading={
        state.messages[0] ? (
          <MessageDate value={state.messages[0].createdAt} />
        ) : null
      }
    >
      {find &&
      inChat.trim() &&
      state.account &&
      state.selected ? (
        <SearchResults
          key={`${state.account}:${state.selected}`}
          connection={connection}
          account={state.account}
          thread={state.selected}
          query={inChat}
          name={name}
          close={() => setInChat("")}
        />
      ) : (
        <>
          {state.messages.map((m, index) => {
            const canSelect = msgSelection.canSelect(m);
            const isChecked = msgSelection.selectedIds.has(m.id);
            const messageNode = (
              <Message
                message={m}
                thread={
                  selectedThread?.id === m.threadId
                    ? selectedThread
                    : undefined
                }
                connection={connection}
                name={name}
                ownUsername={account?.ownUsername}
                onOpenSenderCard={
                  msgSelection.selectingForThread
                    ? undefined
                    : openMessageSenderCard
                }
                onOpenContactCard={
                  msgSelection.selectingForThread
                    ? undefined
                    : (messageId, summary) =>
                        setRequestSelection({
                          card: { messageId, summary },
                        })
                }
              />
            );
            return (
              <ConversationItem key={m.id} messageId={m.id}>
                {msgSelection.selectingForThread ? (
                  <div
                    className={`message-select-row${canSelect ? " is-selectable" : ""}${isChecked ? " is-selected" : ""}`}
                    onClick={(event) => {
                      // Clicks in a dialog a message opened (a portal) reach
                      // here through React but are not inside the row.
                      if (
                        !canSelect ||
                        !event.currentTarget.contains(event.target as Node) ||
                        (event.target as HTMLElement).closest(
                          "button, a, input",
                        )
                      )
                        return;
                      msgSelection.toggleSelect(m);
                    }}
                  >
                    <button
                      type="button"
                      role="checkbox"
                      aria-checked={isChecked}
                      aria-label={t("forward.selectMessage")}
                      disabled={!canSelect}
                      className="message-select-check"
                      onClick={() => msgSelection.toggleSelect(m)}
                    >
                      {isChecked && <Icon name="check" />}
                    </button>
                    {messageNode}
                  </div>
                ) : (
                  messageNode
                )}
                {state.messages[index + 1] &&
                  date(m.createdAt).toDateString() !==
                    date(
                      state.messages[index + 1].createdAt,
                    ).toDateString() && (
                    <MessageDate
                      value={state.messages[index + 1].createdAt}
                    />
                  )}
              </ConversationItem>
            );
          })}
          {state.sends
            .filter(
              (s) =>
                s.threadId === state.selected &&
                !s.dismissed &&
                s.intent?.state !== "cancelled",
            )
            .map((s) => (
              <ConversationItem
                key={s.key}
                messageId={`pending:${s.key}`}
              >
                <Pending
                  send={s}
                  check={() => session.checkSend(s.key)}
                  cancel={() => session.cancelSend(s.key)}
                  dismiss={() => session.dismissSend(s.key)}
                />
              </ConversationItem>
            ))}
          <ConversationItem messageId="pending-media">
            {state.account && (
              <PendingAttachments
                key={state.account}
                connection={connection}
                account={state.account}
                threadId={state.selected}
                messages={state.messages}
              />
            )}
            {!state.loading &&
              state.selected &&
              state.messages.length === 0 && (
                <p className="empty-chat">
                  {t("main.startConversation")}
                </p>
              )}
          </ConversationItem>
        </>
      )}
    </ConversationScroll>
  );
}
