import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { NativeMessage, NativeThread } from "@agent-wechat/shared";
import { HubAvatar } from "./avatars.tsx";
import { AvatarMenu } from "./avatar-menu.tsx";
import { ChatHistoryCard } from "./chat-history-viewer.tsx";
import type { Connection } from "./connection.ts";
import { messageSenderCardTarget, type ContactCardSummary } from "./contact-card-helpers.ts";
import { useConversationNavigation } from "./conversation-navigation.tsx";
import { emojiText } from "./emoji-text.ts";
import { GroupNoteBubble } from "./group-note.tsx";
import { HistorySearch } from "./history-search.ts";
import { formatLocale, t } from "./i18n.ts";
import { LocationMessage } from "./location-message.tsx";
import { MediaCard } from "./media.tsx";
import { MessageActions } from "./message-actions.tsx";
import { messagePresentation, recallText, textMessageLink, textUnavailable } from "./message-presentation.ts";
import { MessageSummaryCard } from "./message-summary.tsx";
import { MessageTranslationPanel } from "./message-translation.tsx";
import { messageDate as date, messageTime as time } from "./message-time.ts";
import { PatLine } from "./pat-line.tsx";
import { patTargetOf } from "./pats.ts";
import { PendingMessage, type PendingStatus } from "./pending-send.tsx";
import { isMediaReply, quotedText } from "./quote-preview.ts";
import { PendingQuote, QuotedReply } from "./quoted-reply.tsx";
import { canPartialQuoteMessage, formatPartialQuoteText, type ReplyDraft } from "./selection-quote.ts";
import type { PendingSend } from "./session.ts";
import { SharedLink } from "./shared-link.tsx";
import { SystemNotice } from "./system-notice.tsx";
import { Button, ErrorNotice, Icon } from "./ui.tsx";

export function SearchResults({
  connection,
  account,
  thread,
  query,
  name,
  close,
}: {
  connection: Connection;
  account: string;
  thread: string;
  query: string;
  name: (id: string) => string;
  close: () => void;
}) {
  const [search] = useState(() => new HistorySearch(connection.session.client, account, thread));
  const state = useSyncExternalStore(search.subscribe, search.snapshot);
  useEffect(() => {
    const timer = setTimeout(() => void search.search(query), 250);
    return () => clearTimeout(timer);
  }, [search, query]);
  useEffect(() => () => search.close(), [search]);
  const current = state.query === query.trim();
  const stoppedBeforeFirstPage = current && !state.loading && !state.error && state.stopped && !state.items.length && !state.nextCursor;
  return (
    <section aria-label={t("main.conversationSearchResults")} className="history-search">
      <div className="history-search-status">
        <span role="status">
          {!current || state.loading
            ? t("main.searchingHistoryAgentWechatHub")
            : stoppedBeforeFirstPage
              ? t("main.searchStopped")
              : t(state.nextCursor ? "main.matchesInConversationMore" : "main.matchesInConversation", { count: state.items.length })}
        </span>
        <span className="history-search-actions">
          {current && state.loading && (
            <button type="button" onClick={() => search.stop()}>
              {t("main.stopSearch")}
            </button>
          )}
          <button type="button" onClick={close}>
            {t("main.backChat")}
          </button>
        </span>
      </div>
      {current && state.error && (
        <ErrorNotice>
          {state.error}{" "}
          <button type="button" onClick={() => void (state.nextCursor ? search.more() : search.search(query))}>
            {t("main.retrySearch")}
          </button>
        </ErrorNotice>
      )}
      {current && state.items.map((message) => <Message key={message.id} message={message} connection={connection} name={name} />)}
      {stoppedBeforeFirstPage && (
        <button type="button" className="load-history" onClick={() => void search.search(query)}>
          {t("main.retrySearch")}
        </button>
      )}
      {current && state.nextCursor && (!state.loading || state.items.length > 0) && (
        <button type="button" className="load-history" disabled={state.loading} onClick={() => void search.more()}>
          {t("main.loadMoreMatches")}
        </button>
      )}
      {current && !state.loading && !state.error && !state.stopped && !state.items.length && !state.nextCursor && (
        <p className="empty-chat">{t("main.noMatchesHistoryAvailableAgent")}</p>
      )}
    </section>
  );
}

export function Pending({
  send,
  check,
  retry,
  cancel,
  dismiss,
}: {
  send: PendingSend;
  check: () => Promise<void>;
  retry?: () => Promise<void>;
  cancel: () => Promise<void>;
  dismiss: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
    } finally {
      setBusy(false);
    }
  };
  const state = send.intent?.state;
  const uncertain = Boolean(send.uncertain) || state === "needs_review";
  const failed = !uncertain && (state === "rejected" || state === "failed" || Boolean(send.failed));
  const canRetry = failed && !state && Boolean(send.retrySubmission) && Boolean(retry);
  const sendState = state || (uncertain ? "uncertain" : failed ? "failed" : "submitting");
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (uncertain || failed) return;
    // Texts settle through hub events. If those are late, offer to ask.
    const timer = setTimeout(() => setSlow(true), 20_000);
    return () => clearTimeout(timer);
  }, [sendState, uncertain, failed]);
  const status: PendingStatus = uncertain
    ? { kind: "uncertain" }
    : failed
      ? { kind: "failed" }
      : state === "accepted"
        ? { kind: "sent", at: time(send.intent!.createdAt) }
        : {
            kind: "sending",
            cancel: state === "queued" ? () => void run(cancel) : undefined,
            cancelling: busy,
          };
  return (
    <PendingMessage
      status={status}
      busy={busy}
      data-send-state={sendState}
      note={
        uncertain ? (
          <>
            {t("media.checkConversationBeforeSendingAgain")}
            {send.error && <small className="send-explanation">{send.error}</small>}
          </>
        ) : failed ? (
          send.error || t("media.notSent")
        ) : slow && state === "accepted" ? (
          t("media.acceptedLoadingMessage")
        ) : undefined
      }
      actions={
        (uncertain || failed || slow) && (
          <>
            {!failed && (
              <button type="button" disabled={busy} onClick={() => void run(check)}>
                {t("main.checkStatus")}
              </button>
            )}
            {canRetry && retry && (
              <button type="button" disabled={busy} onClick={() => void run(retry)}>
                {t("media.retry")}
              </button>
            )}
            {(uncertain || failed) && (
              <button type="button" disabled={busy} onClick={dismiss}>
                {t("main.dismiss")}
              </button>
            )}
          </>
        )
      }
    >
      <div className="bubble">
        {send.quote && <PendingQuote preview={send.quotePreview} />}
        <p>{emojiText(send.text)}</p>
      </div>
    </PendingMessage>
  );
}

export function ReplyPreview({ reply, name, invalid, cancel }: { reply: ReplyDraft; name: (id: string) => string; invalid: boolean; cancel: () => void }) {
  const { message, partial } = reply;
  const navigation = useConversationNavigation();
  const sender = message.direction === "outgoing" ? t("main.you") : name(message.senderId || message.threadId);
  const previewText = partial ? formatPartialQuoteText(partial) : quotedText(message);
  return (
    <div className="composer-reply" role="region" aria-label={partial ? t("quotedReply.quotedExcerpt") : t("main.replyingMessage")}>
      <Icon name={partial ? "quote" : "reply"} />
      <button className="reply-source" onClick={() => void navigation?.jump(message)}>
        <strong>
          {sender}
          {partial && <span className="reply-excerpt-badge">{t("quotedReply.excerpt")}</span>}
        </strong>
        <span>
          {invalid ? (message.recall ? t("main.messageRecalled") : t("main.messageUnavailable")) : emojiText(previewText.replace(/\s+/g, " ").slice(0, 240))}
        </span>
      </button>
      <Button icon="close" label={t("main.cancelReply")} onClick={cancel} />
    </div>
  );
}

export function MessageDate({ value }: { value: string | null }) {
  return (
    <div className="date-label">
      {date(value).toLocaleDateString(formatLocale(), {
        month: "long",
        day: "numeric",
      })}
    </div>
  );
}

export function Message({
  message: m,
  thread,
  connection,
  name,
  ownUsername,
  onOpenSenderCard,
  onOpenContactCard,
}: {
  message: NativeMessage;
  thread?: NativeThread;
  connection: Connection;
  name: (id: string) => string;
  ownUsername?: string | null;
  onOpenSenderCard?: (senderId: string, groupId?: string) => void;
  onOpenContactCard?: (messageId: string, summary: ContactCardSummary) => void;
}) {
  const navigation = useConversationNavigation();
  const article = useRef<HTMLElement>(null);
  const own = m.direction === "outgoing";
  const presentation = messagePresentation(m);
  const textLink = textMessageLink(m);
  if (presentation === "system") {
    return (
      <SystemNotice
        messageId={m.id}
        text={m.body?.trim() || t("main.systemMessage")}
        timestamp={time(m.createdAt)}
        dateTime={date(m.createdAt).toISOString()}
      />
    );
  }
  if (presentation === "pat") return <PatLine message={m} connection={connection} timestamp={time(m.createdAt)} dateTime={date(m.createdAt).toISOString()} />;
  if (presentation === "recalled" && (!m.senderId || !["incoming", "outgoing"].includes(m.direction ?? "")))
    return (
      <article className="message recall-notice" data-message-id={m.id}>
        <div className="message-line">
          <span className="recalled">{recallText(m)}</span>
          <time className="message-time" dateTime={date(m.createdAt).toISOString()}>
            {time(m.createdAt)}
          </time>
        </div>
      </article>
    );
  const trimmedSenderId = m.senderId?.trim() || "";
  const senderName = own ? t("main.you") : name(trimmedSenderId || m.threadId);
  const avatar = <HubAvatar connection={connection} account={m.accountId} username={trimmedSenderId || (!own ? m.threadId : null)} name={senderName} />;
  const senderCardTarget = onOpenSenderCard ? messageSenderCardTarget(m, ownUsername, thread) : null;
  const patTarget = patTargetOf(m, ownUsername);
  return (
    <article
      ref={article}
      className={`message ${own ? "own" : ""}${navigation?.target?.id === m.id ? " quote-target" : ""}`}
      data-message-id={m.id}
      data-direction={m.direction}
    >
      {senderCardTarget ? (
        <button
          type="button"
          className="message-avatar-btn"
          aria-label={t("contactsUi.openContactCard", { name: senderName })}
          title={t("contactsUi.openContactCard", { name: senderName })}
          onClick={() => onOpenSenderCard!(senderCardTarget.senderId, senderCardTarget.groupId)}
        >
          {avatar}
        </button>
      ) : (
        avatar
      )}
      <AvatarMenu
        message={m}
        senderId={patTarget}
        name={senderName}
        self={own}
        connection={connection}
        disabled={!patTarget || presentation === "recalled"}
        onViewContact={senderCardTarget && onOpenSenderCard ? () => onOpenSenderCard(senderCardTarget.senderId, senderCardTarget.groupId) : undefined}
        container={article}
      />
      <div className="message-body">
        {!own && (
          <div className="message-meta">
            <b>{name(trimmedSenderId || m.threadId)}</b>
          </div>
        )}
        <div className="message-line">
          <div className="message-content">
            <MessageActions message={m} connection={connection} />
            {presentation === "recalled" ? (
              <div className="bubble recalled">{recallText(m)}</div>
            ) : presentation === "text" ? (
              <div className="bubble">
                <p data-partial-quote-message-id={canPartialQuoteMessage(m) ? m.id : undefined}>
                  {textLink ? (
                    <a href={textLink.href} target="_blank" rel="noopener noreferrer">
                      {m.body}
                    </a>
                  ) : (
                    emojiText(m.body || (m.type >= 10000 ? t("main.systemMessage") : ""))
                  )}
                </p>
                <MessageTranslationPanel message={m} connection={connection} />
              </div>
            ) : presentation === "group_note" && m.summary?.kind === "group_note" ? (
              <GroupNoteBubble message={{ ...m, summary: m.summary }} connection={connection} />
            ) : presentation === "forwarded" && m.chatHistory ? (
              <ChatHistoryCard message={m} history={m.chatHistory} connection={connection} />
            ) : presentation === "reply" || presentation === "forwarded" ? (
              <div className={`bubble ${presentation}-message`}>
                {presentation === "reply" ? (
                  <QuotedReply message={m} connection={connection} name={name} />
                ) : (
                  <div className="message-context">
                    <Icon name="chat" />
                    {t("main.forwardedMessages")}
                  </div>
                )}
                <p data-partial-quote-message-id={presentation === "reply" && canPartialQuoteMessage(m) ? m.id : undefined}>
                  {emojiText(m.body || (presentation === "reply" ? t("main.replyTextUnavailable") : t("main.forwardedContentUnavailable")))}
                </p>
                {presentation === "reply" && <MessageTranslationPanel message={m} connection={connection} />}
              </div>
            ) : presentation === "link" && m.link ? (
              <SharedLink message={m} connection={connection} />
            ) : presentation === "location" && m.location ? (
              <LocationMessage location={m.location} />
            ) : presentation === "summary" && m.summary ? (
              <MessageSummaryCard
                summary={m.summary}
                direction={m.direction}
                connection={connection}
                account={m.accountId}
                messageId={m.id}
                onOpenContactCard={onOpenContactCard}
              />
            ) : presentation === "media" ? (
              isMediaReply(m) ? (
                <div className="media-reply">
                  <QuotedReply message={m} connection={connection} name={name} />
                  <MediaCard message={m} connection={connection} />
                </div>
              ) : (
                <MediaCard message={m} connection={connection} />
              )
            ) : (
              <div className="bubble unsupported-message">
                <p>{textUnavailable(m) ? t("main.textUnavailable") : t("main.wechatMessageTypeIsnT")}</p>
              </div>
            )}
          </div>
          <time className="message-time" dateTime={date(m.createdAt).toISOString()}>
            {time(m.createdAt)}
          </time>
        </div>
      </div>
    </article>
  );
}
