import { useMemo, useSyncExternalStore, type ReactNode } from "react";
import type { NativeThread } from "@agent-wechat/shared";
import type { RequestSelection } from "./contact-requests.tsx";
import { t } from "./i18n.ts";
import type { Connection } from "./connection.ts";
import type { Account, HubSession, SessionState } from "./session.ts";
import { Icon } from "./ui.tsx";
import { PendingAttachments } from "./media.tsx";
import { MediaCollageMessage } from "./media-collage.tsx";
import { buildMessageAnchorMap, entryCreatedAt, entryLastCreatedAt, groupConversationMessages } from "./media-groups.ts";
import { activeBatchSuppressedIds, type PendingMedia } from "./media-outbox.ts";
import { messageDate as date } from "./message-time.ts";
import type { ViewRoute } from "./routes.ts";
import type { useMessageSelection } from "./message-selection.ts";
import { useConversationNavigation } from "./conversation-navigation.tsx";
import { ConversationScroll, ConversationItem } from "./conversation-scroll.tsx";
import { Message, MessageDate, Pending, SearchResults } from "./chat-message.tsx";
import { useReply } from "./reply-context.ts";
import { SelectionQuotePopover } from "./selection-quote-popover.tsx";

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_OUTBOX: PendingMedia[] = [];
const EMPTY_OUTBOX_SNAPSHOT = () => EMPTY_OUTBOX;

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
  const navigation = useConversationNavigation();
  const replyContext = useReply();
  const outbox = state.account ? connection.mediaOutbox(state.account) : null;
  const pendingMedia = useSyncExternalStore(outbox ? outbox.subscribe : NOOP_SUBSCRIBE, outbox ? outbox.snapshot : EMPTY_OUTBOX_SNAPSHOT);
  const suppressed = useMemo(() => activeBatchSuppressedIds(pendingMedia, state.selected, state.messages), [pendingMedia, state.selected, state.messages]);
  const visibleMessages = useMemo(() => {
    if (suppressed.ids.size === 0 && suppressed.serverIds.size === 0) return state.messages;
    const targetedId = navigation?.target?.id;
    return state.messages.filter(
      (message) => message.id === targetedId || (!suppressed.ids.has(message.id) && (!message.serverId || !suppressed.serverIds.has(message.serverId))),
    );
  }, [state.messages, suppressed, navigation?.target?.id]);
  const entries = useMemo(() => groupConversationMessages(visibleMessages), [visibleMessages]);
  const anchorMap = useMemo(() => buildMessageAnchorMap(entries), [entries]);
  const resolveAnchorId = (id: string) => anchorMap.get(id) ?? id;

  const pendingSends = state.sends.filter((s) => s.threadId === state.selected && !s.dismissed && s.intent?.state !== "cancelled");
  const emptyNotice =
    !state.loading && state.selected && state.messages.length === 0 && pendingSends.length === 0 ? (
      <ConversationItem messageId="empty-chat">
        <p className="empty-chat">{t("main.startConversation")}</p>
      </ConversationItem>
    ) : null;
  return (
    <>
      <SelectionQuotePopover messages={visibleMessages} enabled={!(find && inChat.trim()) && !!replyContext?.partialEnabled} />
      <ConversationScroll
        key={`${state.account}:${state.selected}:${!!(find && inChat.trim())}`}
        searching={!!(find && inChat.trim())}
        resolveAnchorId={resolveAnchorId}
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
        leading={entries[0] ? <MessageDate value={entryCreatedAt(entries[0])} /> : null}
      >
        {find && inChat.trim() && state.account && state.selected ? (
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
            {entries.map((entry, index) => {
              const nextEntry = entries[index + 1];
              const dateSeparator =
                nextEntry && date(entryLastCreatedAt(entry)).toDateString() !== date(entryCreatedAt(nextEntry)).toDateString() ? (
                  <MessageDate value={entryCreatedAt(nextEntry)} />
                ) : null;

              let canSelect: boolean;
              let checkedState: boolean | "mixed";
              let isRowSelected: boolean;
              let selectLabel: string;
              let onToggleRow: () => void;
              let contentNode: ReactNode;

              if (entry.kind === "collage") {
                const selectable = entry.messages.filter((m) => msgSelection.canSelect(m));
                canSelect = selectable.length > 0;
                const selectedCount = selectable.filter((m) => msgSelection.selectedIds.has(m.id)).length;
                const allChecked = canSelect && selectedCount === selectable.length;
                const someChecked = selectedCount > 0 && !allChecked;
                checkedState = allChecked ? true : someChecked ? "mixed" : false;
                isRowSelected = allChecked || someChecked;
                selectLabel = t("mediaCollage.selectMediaSet", { count: entry.messages.length });
                onToggleRow = () => msgSelection.toggleSelectMany(entry.messages);
                contentNode = (
                  <MediaCollageMessage
                    messages={entry.messages}
                    groupId={entry.groupId}
                    thread={selectedThread?.id === entry.messages[0].threadId ? selectedThread : undefined}
                    connection={connection}
                    name={name}
                    ownUsername={account?.ownUsername}
                    onOpenSenderCard={msgSelection.selectingForThread ? undefined : openMessageSenderCard}
                  />
                );
              } else {
                const m = entry.message;
                canSelect = msgSelection.canSelect(m);
                const isChecked = msgSelection.selectedIds.has(m.id);
                checkedState = isChecked;
                isRowSelected = isChecked;
                selectLabel = t("forward.selectMessage");
                onToggleRow = () => msgSelection.toggleSelect(m);
                contentNode = (
                  <Message
                    message={m}
                    thread={selectedThread?.id === m.threadId ? selectedThread : undefined}
                    connection={connection}
                    name={name}
                    ownUsername={account?.ownUsername}
                    onOpenSenderCard={msgSelection.selectingForThread ? undefined : openMessageSenderCard}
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
              }

              return (
                <ConversationItem key={entry.id} messageId={entry.id}>
                  {msgSelection.selectingForThread ? (
                    <div
                      className={`message-select-row${canSelect ? " is-selectable" : ""}${isRowSelected ? " is-selected" : ""}`}
                      onClick={(event) => {
                        // Clicks in a dialog a message opened (a portal) reach
                        // here through React but are not inside the row.
                        if (!canSelect || !event.currentTarget.contains(event.target as Node) || (event.target as HTMLElement).closest("button, a, input"))
                          return;
                        onToggleRow();
                      }}
                    >
                      <button
                        type="button"
                        role="checkbox"
                        aria-checked={checkedState}
                        aria-label={selectLabel}
                        disabled={!canSelect}
                        className="message-select-check"
                        onClick={onToggleRow}
                      >
                        {checkedState === true ? (
                          <Icon name="check" />
                        ) : checkedState === "mixed" ? (
                          <span className="message-select-check-mixed" aria-hidden="true" />
                        ) : null}
                      </button>
                      {contentNode}
                    </div>
                  ) : (
                    contentNode
                  )}
                  {dateSeparator}
                </ConversationItem>
              );
            })}
            {pendingSends.map((s) => (
              <ConversationItem key={s.key} messageId={`pending:${s.key}`}>
                <Pending
                  send={s}
                  check={() => session.checkSend(s.key)}
                  retry={() => session.retrySend(s.key)}
                  cancel={() => session.cancelSend(s.key)}
                  dismiss={() => session.dismissSend(s.key)}
                />
              </ConversationItem>
            ))}
            {state.account ? (
              <PendingAttachments
                key={state.account}
                connection={connection}
                account={state.account}
                threadId={state.selected}
                messages={state.messages}
                empty={emptyNotice}
              />
            ) : (
              emptyNotice
            )}
          </>
        )}
      </ConversationScroll>
    </>
  );
}
