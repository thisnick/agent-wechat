import { useState, useSyncExternalStore } from "react";
import type { NativeMessage, NativeThreadMessage } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { embeddedQuotePreview, localQuote } from "./quote-preview.ts";
import { MediaCard } from "./media.tsx";
import { SharedLink } from "./shared-link.tsx";
import { useConversationNavigation } from "./conversation-navigation.tsx";
import { emojiText } from "./emoji-text.ts";

export function QuotedReply({ message, connection, name }: { message: NativeMessage; connection: Connection; name: (id: string) => string }) {
  const state = useSyncExternalStore(connection.session.subscribe, connection.session.snapshot);
  const local = localQuote(message, state.messages);
  const quote = embeddedQuotePreview(message, local);
  const navigation = useConversationNavigation();
  const [jumping, setJumping] = useState(false);
  const [jumpProblem, setJumpProblem] = useState<"not_found" | "failed" | null>(null);
  const canJump = !!message.quote && !!navigation;
  async function jump() {
    if (!navigation || jumping) return;
    setJumping(true);
    setJumpProblem(null);
    const outcome = await navigation.jumpQuote(message);
    setJumping(false);
    setJumpProblem(outcome.status === "not_found" || outcome.status === "failed" ? outcome.status : null);
  }
  return (
    <blockquote
      className="quote-preview"
      aria-label={quote.isPartial ? t("quotedReply.quotedExcerpt") : t("quotedReply.quotedMessage")}
      role={canJump ? "button" : undefined}
      tabIndex={canJump ? 0 : undefined}
      aria-busy={jumping || undefined}
      title={canJump ? t("quotedReply.goQuotedMessage") : undefined}
      onClick={canJump ? () => void jump() : undefined}
      onKeyDown={(event) => {
        if (canJump && ["Enter", " "].includes(event.key)) {
          event.preventDefault();
          void jump();
        }
      }}
    >
      <strong>
        {quote.own ? t("quotedReply.you") : quote.senderName ? quote.senderName : quote.senderId ? name(quote.senderId) : t("quotedReply.quotedMessage")}
      </strong>
      {quote.content?.link ? (
        <SharedLink message={quote.content} connection={connection} compact />
      ) : quote.content ? (
        <MediaCard message={quote.content} connection={connection} previewOnly />
      ) : quote.text ? (
        <p>{emojiText(quote.text)}</p>
      ) : null}
      {(jumping || jumpProblem) && (
        <small role="status">
          {jumping ? t("quotedReply.findingMessage") : jumpProblem === "failed" ? t("quotedReply.couldntLoadHistory") : t("quotedReply.messageIsnTChatS")}
        </small>
      )}
    </blockquote>
  );
}

/** Local quote header shown inside or above a text or media send before it settles. */
export function PendingQuote({ preview }: { preview?: NativeThreadMessage }) {
  return (
    <div className="pending-quote">
      <strong>{preview?.senderName || t("main.quotedMessage")}</strong>
      <span>{emojiText(preview?.text || t("main.reply"))}</span>
    </div>
  );
}
