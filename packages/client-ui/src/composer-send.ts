import type { Dispatch, MutableRefObject, SetStateAction } from "react";
import type { NativeMessage, QuoteSendReference } from "@agent-wechat/shared";
import { sendAttachmentBatch, type AttachmentDraft } from "./attachment-drafts.ts";
import { buildMediaQuote, clearCachedReplyQuote, planComposerReply, replyTargetLabel, type StickerSendOutcome } from "./composer-reply.ts";
import type { Connection } from "./connection.ts";
import type { ContactCardDraft } from "./contact-card-helpers.ts";
import type { MediaOutbox } from "./media-outbox.ts";
import type { MentionToken } from "./mentions.ts";
import { readableError, type HubSession, type SessionState } from "./session.ts";
import type { StickerDraft } from "./stickers.tsx";

export type ComposerSendParams = {
  connection: Connection;
  session: HubSession;
  state: SessionState;
  active: boolean;
  draftKey: string;
  draftKeyNow: MutableRefObject<string>;
  draft: string;
  draftsNow: MutableRefObject<Record<string, string>>;
  draftMentions: MentionToken[];
  attachments: AttachmentDraft;
  stickerDraft: StickerDraft | undefined;
  stickerDraftsNow: MutableRefObject<Record<string, StickerDraft>>;
  contactCardDraft: ContactCardDraft | undefined;
  contactCardDraftsNow: MutableRefObject<Record<string, ContactCardDraft>>;
  reply: NativeMessage | undefined;
  replyInvalid: boolean;
  canQuoteText: boolean;
  canQuoteMedia: boolean;
  pendingQuote: MutableRefObject<QuoteSendReference | undefined>;
  setQuoteRestoring: Dispatch<SetStateAction<boolean>>;
  setReplyDrafts: Dispatch<SetStateAction<Record<string, NativeMessage>>>;
  setDrafts: Dispatch<SetStateAction<Record<string, string>>>;
  setMentionDrafts: Dispatch<SetStateAction<Record<string, MentionToken[]>>>;
  changeDraft: (next: string, mentions?: MentionToken[]) => void;
  clearReply: () => void;
  focusMessage: () => void;
  name: (id: string) => string;
  mentionProblems: Record<string, boolean>;
  allMentionBlocked: boolean;
  setAttachmentSendError: Dispatch<SetStateAction<{ target: string; message: string } | null>>;
  onTypingMessageSent: (sentText: boolean) => void;
  onSupportMessageSent: () => void;
  sendStagedSticker: (
    account: string,
    target: string,
    conversation: string,
    draft: StickerDraft,
    quote?: QuoteSendReference,
    quoteLabel?: string,
  ) => Promise<StickerSendOutcome>;
  sendStagedContactCard: (account: string, target: string, conversation: string, draft: ContactCardDraft) => Promise<void>;
};

function didTextAccept(session: HubSession, beforeKeys: Set<string> | null): boolean {
  return (
    beforeKeys !== null &&
    !session
      .snapshot()
      .sends.some(
        (item) =>
          !beforeKeys.has(item.key) &&
          (item.uncertain || !!item.error || item.intent?.state === "failed" || item.intent?.state === "needs_review" || item.intent?.state === "cancelled"),
      )
  );
}

function didMediaAccept(outbox: MediaOutbox | null, beforeKeys: Set<string> | null): boolean {
  return (
    outbox !== null &&
    beforeKeys !== null &&
    !outbox
      .snapshot()
      .some(
        (item) =>
          !beforeKeys.has(item.key) &&
          (item.uncertain ||
            !!item.error ||
            item.stage === "failed" ||
            item.stage === "cancelled" ||
            item.job?.state === "failed" ||
            item.job?.state === "partial" ||
            item.job?.state === "needs_review" ||
            item.job?.state === "cancelled"),
      )
  );
}

/**
 * Orchestrates composer sending across text, quoted/unquoted stickers, contact cards, and
 * media/file attachments while preserving reply drafts until a carrier actually submits.
 */
export function useComposerSend(params: ComposerSendParams): () => void {
  const {
    connection,
    session,
    state,
    active,
    draftKey,
    draftKeyNow,
    draft,
    draftsNow,
    draftMentions,
    attachments,
    stickerDraft,
    stickerDraftsNow,
    contactCardDraft,
    contactCardDraftsNow,
    reply,
    replyInvalid,
    canQuoteText,
    canQuoteMedia,
    pendingQuote,
    setQuoteRestoring,
    setReplyDrafts,
    setDrafts,
    setMentionDrafts,
    changeDraft,
    clearReply,
    focusMessage,
    name,
    mentionProblems,
    allMentionBlocked,
    setAttachmentSendError,
    onTypingMessageSent,
    onSupportMessageSent,
    sendStagedSticker,
    sendStagedContactCard,
  } = params;

  function clearSentReply(target: string, accountId: string, threadId: string, messageId: string) {
    if (target === draftKeyNow.current && pendingQuote.current?.messageId === messageId) {
      pendingQuote.current = undefined;
      setQuoteRestoring(false);
    }
    setReplyDrafts((replies) => {
      if (replies[target]?.id !== messageId) return replies;
      const updated = { ...replies };
      delete updated[target];
      return updated;
    });
    clearCachedReplyQuote(connection.cache, accountId, threadId, messageId);
  }

  return function send() {
    const text = draftsNow.current[draftKey] ?? draft;
    const replyQuote = reply?.serverId ? { messageId: reply.id, serverId: reply.serverId } : undefined;
    const replyPlan = planComposerReply({
      hasReply: !!reply,
      hasText: !!text.trim(),
      files: attachments.files,
      hasSticker: !!stickerDraft,
      hasContactCard: !!contactCardDraft,
      quotedTextSend: canQuoteText,
      quotedMediaSend: canQuoteMedia,
      replyQuote,
      stickerAttempt: stickerDraft,
    });
    if (
      (!text.trim() && !attachments.files.length && !stickerDraft && !contactCardDraft) ||
      !!stickerDraft?.busy ||
      !!contactCardDraft?.busy ||
      replyPlan.blocked ||
      !!attachments.submission ||
      !state.account ||
      !state.selected ||
      !active ||
      replyInvalid ||
      pendingQuote.current ||
      mentionProblems[draftKey] ||
      allMentionBlocked
    )
      return;
    const sendTarget = draftKey,
      stickerAccount = state.account,
      stickerConversation = state.selected,
      stagedSticker = stickerDraft,
      stagedCard = contactCardDraft;
    const mediaReply = replyPlan.carrier === "media" ? buildMediaQuote(reply, name) : undefined;
    const stickerQuote = replyPlan.carrier === "sticker" ? replyQuote : undefined;
    const stickerQuoteLabel = stickerQuote ? replyTargetLabel(reply, name) : undefined;
    const batch = attachments.files.length ? connection.attachmentDrafts.claim(state.account, state.selected) : null;
    if (attachments.files.length && !batch) return;
    const outbox = batch ? connection.mediaOutbox(batch.account) : null;
    setAttachmentSendError(null);
    onTypingMessageSent(!!text.trim());
    if (text.trim()) {
      connection.cache.writeState(state.account, state.selected, null, "drafts");
      changeDraft("");
      clearReply();
    } else if (replyPlan.carrier === "media") {
      focusMessage();
    }
    const beforeTextSendKeys = text.trim() ? new Set(session.snapshot().sends.map((item) => item.key)) : null;
    const beforeMediaKeys = outbox ? new Set(outbox.snapshot().map((item) => item.key)) : null;
    void (text.trim() ? session.send(text, replyPlan.carrier === "text" ? reply : undefined, draftMentions) : Promise.resolve(true))
      .then(async (queued) => {
        if (!queued) {
          const current = batch ? connection.attachmentDrafts.finish(batch, false) : true;
          if (!current) return;
          // Keep new input, including its recipient identities, if typing resumed.
          if (!draftsNow.current[sendTarget]) {
            // Restore to the original conversation even if navigation changed.
            draftsNow.current = { ...draftsNow.current, [sendTarget]: text };
            setDrafts((values) => ({ ...values, [sendTarget]: text }));
            setMentionDrafts((values) => ({ ...values, [sendTarget]: draftMentions }));
            if (reply) setReplyDrafts((replies) => (replies[sendTarget] ? replies : { ...replies, [sendTarget]: reply }));
          }
          return;
        }
        let stickerSent = false;
        if (stagedSticker && replyPlan.carrier === "sticker") {
          void session.readOnInteraction(stickerAccount, stickerConversation);
          const outcome = await sendStagedSticker(stickerAccount, sendTarget, stickerConversation, stagedSticker, stickerQuote, stickerQuoteLabel);
          stickerSent = outcome.sent;
          if (!stickerSent) {
            if (batch) connection.attachmentDrafts.finish(batch, false);
            return;
          }
          if (outcome.quotedMessageId) {
            clearSentReply(sendTarget, stickerAccount, stickerConversation, outcome.quotedMessageId);
          }
        }
        const current = batch ? connection.attachmentDrafts.finish(batch, true) : true;
        if (stagedSticker && replyPlan.carrier !== "sticker") {
          void session.readOnInteraction(stickerAccount, stickerConversation);
          const outcome = await sendStagedSticker(stickerAccount, sendTarget, stickerConversation, stagedSticker);
          stickerSent = outcome.sent;
          if (stickerSent && outcome.quotedMessageId) {
            clearSentReply(sendTarget, stickerAccount, stickerConversation, outcome.quotedMessageId);
          }
        }
        if (stagedCard) await sendStagedContactCard(stickerAccount, sendTarget, stickerConversation, stagedCard);
        if (current && batch && outbox) {
          void session.readOnInteraction(batch.account, batch.thread);
          const onQuoteSubmitted = replyPlan.carrier === "media" && reply ? () => clearSentReply(sendTarget, batch.account, batch.thread, reply.id) : undefined;
          await sendAttachmentBatch(outbox, batch, mediaReply, onQuoteSubmitted);
        }
        const textAccepted = didTextAccept(session, beforeTextSendKeys);
        const mediaAccepted = current && batch !== null && didMediaAccept(outbox, beforeMediaKeys);
        const stickerAccepted = stickerSent && !stickerDraftsNow.current[sendTarget]?.error;
        const cardAccepted = !!stagedCard && !contactCardDraftsNow.current[sendTarget]?.error;
        if (textAccepted || mediaAccepted || stickerAccepted || cardAccepted) {
          onSupportMessageSent();
        }
      })
      .catch((error) => {
        if (batch) connection.attachmentDrafts.finish(batch, false);
        setAttachmentSendError({ target: sendTarget, message: readableError(error) });
      });
  };
}
