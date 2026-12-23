import { useEffect, useRef, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import type { QuoteSendReference } from "@agent-wechat/shared";
import { sendAttachmentBatch, type AttachmentBatchSendResult, type AttachmentDraft } from "./attachment-drafts.ts";
import {
  buildMediaQuote,
  clearCachedReplyQuote,
  planComposerReply,
  removeReplyDraftIfMatches,
  replyTargetLabel,
  shouldRestoreUnsentMediaReply,
  type StickerSendOutcome,
} from "./composer-reply.ts";
import type { Connection } from "./connection.ts";
import type { ContactCardDraft } from "./contact-card-helpers.ts";
import type { MediaOutbox } from "./media-outbox.ts";
import type { MentionToken } from "./mentions.ts";
import { canReply } from "./reply.ts";
import { buildQuoteSendReference, type ReplyDraft } from "./selection-quote.ts";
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
  reply: ReplyDraft | undefined;
  replyInvalid: boolean;
  canQuoteText: boolean;
  canQuoteMedia: boolean;
  pendingQuote: MutableRefObject<QuoteSendReference | undefined>;
  setQuoteRestoring: Dispatch<SetStateAction<boolean>>;
  setReplyDrafts: Dispatch<SetStateAction<Record<string, ReplyDraft>>>;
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

type ClearedReplyRef = MutableRefObject<{ target: string; ref: ReplyDraft } | null>;

function clearSentReplyState(
  params: Pick<ComposerSendParams, "connection" | "draftKeyNow" | "pendingQuote" | "setQuoteRestoring" | "setReplyDrafts">,
  mounted: MutableRefObject<boolean>,
  target: string,
  accountId: string,
  threadId: string,
  messageId: string,
) {
  clearCachedReplyQuote(params.connection.cache, accountId, threadId, messageId);
  if (!mounted.current) return;
  if (target === params.draftKeyNow.current && params.pendingQuote.current?.messageId === messageId) {
    params.pendingQuote.current = undefined;
    params.setQuoteRestoring(false);
  }
  params.setReplyDrafts((replies) => removeReplyDraftIfMatches(replies, target, messageId));
}

function restoreUnsentReplyState(
  params: Pick<
    ComposerSendParams,
    "connection" | "session" | "draftKeyNow" | "draftsNow" | "stickerDraftsNow" | "contactCardDraftsNow" | "pendingQuote" | "setReplyDrafts"
  >,
  mounted: MutableRefObject<boolean>,
  clearedReply: ClearedReplyRef,
  target: string,
  accountId: string,
  threadId: string,
  original: ReplyDraft,
  result: AttachmentBatchSendResult,
  requireEmptyComposer: boolean,
) {
  const canRestore = (hasCurrentReply: boolean) => {
    const current = params.session.snapshot();
    const live = current.messages.find((message) => message.id === original.message.id);
    const sameSession =
      current.account === accountId &&
      current.selected === threadId &&
      current.accounts.find((item) => item.id === accountId)?.authenticated !== false &&
      current.selectedGroup?.isInGroup !== false &&
      (!live || (canReply(live) && live.serverId === original.message.serverId));
    const hasComposerDraft =
      requireEmptyComposer &&
      (Boolean(params.draftsNow.current[target]?.trim()) ||
        params.connection.attachmentDrafts.get(accountId, threadId).files.length > 0 ||
        Boolean(params.stickerDraftsNow.current[target]) ||
        Boolean(params.contactCardDraftsNow.current[target]));
    return shouldRestoreUnsentMediaReply({
      hadReply: true,
      quoteSubmitted: result.quoteSubmitted,
      quoteRefused: result.quoteRefused,
      mounted: mounted.current,
      sameTarget: params.draftKeyNow.current === target,
      sameSession,
      hasPendingQuote: !!params.pendingQuote.current,
      hasCurrentReply,
      hasComposerDraft,
    });
  };
  if (!canRestore(false)) return;
  if (clearedReply.current?.target === target && clearedReply.current.ref === original) clearedReply.current = null;
  params.setReplyDrafts((replies) => (canRestore(Boolean(replies[target])) ? { ...replies, [target]: original } : replies));
}

/**
 * Orchestrates composer sending across text, quoted/unquoted stickers, contact cards, and
 * media/file attachments. Consumes the composer reply immediately on Send to prevent duplicate
 * quotes during uploads or account-switch remounts.
 */
export function useComposerSend(params: ComposerSendParams): () => void {
  const mounted = useRef(true);
  const clearedReply = useRef<{ target: string; ref: ReplyDraft } | null>(null);
  if (clearedReply.current && (clearedReply.current.target !== params.draftKey || params.reply !== clearedReply.current.ref)) {
    clearedReply.current = null;
  }
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  return function send() {
    const { connection, session, state, draftKey, attachments, stickerDraft, contactCardDraft, pendingQuote } = params;
    const text = params.draftsNow.current[draftKey] ?? params.draft;
    const reply = params.reply && clearedReply.current?.target === draftKey && clearedReply.current.ref === params.reply ? undefined : params.reply;
    const replyQuote = reply ? buildQuoteSendReference(reply) : undefined;
    const replyPlan = planComposerReply({
      hasReply: !!reply,
      hasPartialQuote: !!reply?.partial,
      hasText: !!text.trim(),
      files: attachments.files,
      hasSticker: !!stickerDraft,
      hasContactCard: !!contactCardDraft,
      quotedTextSend: params.canQuoteText,
      quotedMediaSend: params.canQuoteMedia,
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
      !params.active ||
      params.replyInvalid ||
      pendingQuote.current ||
      params.mentionProblems[draftKey] ||
      params.allMentionBlocked
    )
      return;
    const sendTarget = draftKey,
      accountId = state.account,
      threadId = state.selected,
      stagedSticker = stickerDraft,
      stagedCard = contactCardDraft;
    const mediaReply = replyPlan.carrier === "media" ? buildMediaQuote(reply, params.name) : undefined;
    const stickerQuote = replyPlan.carrier === "sticker" ? replyQuote : undefined;
    const stickerQuoteLabel = stickerQuote ? replyTargetLabel(reply?.message, params.name) : undefined;
    const batch = attachments.files.length ? connection.attachmentDrafts.claim(accountId, threadId) : null;
    if (attachments.files.length && !batch) return;
    const outbox = batch ? connection.mediaOutbox(batch.account) : null;
    params.setAttachmentSendError(null);
    params.onTypingMessageSent(!!text.trim());
    if (text.trim()) {
      if (reply) clearedReply.current = { target: sendTarget, ref: reply };
      connection.cache.writeState(accountId, threadId, null, "drafts");
      params.changeDraft("");
      params.clearReply();
    } else if (reply && (mediaReply || stickerQuote)) {
      clearedReply.current = { target: sendTarget, ref: reply };
      clearSentReplyState(params, mounted, sendTarget, accountId, threadId, reply.message.id);
      if (mediaReply) params.focusMessage();
    }
    const beforeTextSendKeys = text.trim() ? new Set(session.snapshot().sends.map((item) => item.key)) : null;
    const beforeMediaKeys = outbox ? new Set(outbox.snapshot().map((item) => item.key)) : null;
    void (text.trim() ? session.send(text, replyPlan.carrier === "text" ? reply : undefined, params.draftMentions) : Promise.resolve(true))
      .then(async (queued) => {
        if (!queued) {
          const current = batch ? connection.attachmentDrafts.finish(batch, false) : true;
          if (!current || !mounted.current) return;
          // Keep new input, including its recipient identities, if typing resumed.
          if (!params.draftsNow.current[sendTarget]) {
            // Restore to the original conversation even if navigation changed.
            params.draftsNow.current = { ...params.draftsNow.current, [sendTarget]: text };
            params.setDrafts((values) => ({ ...values, [sendTarget]: text }));
            params.setMentionDrafts((values) => ({ ...values, [sendTarget]: params.draftMentions }));
            if (reply) {
              if (clearedReply.current?.target === sendTarget && clearedReply.current.ref === reply) clearedReply.current = null;
              params.setReplyDrafts((replies) => (replies[sendTarget] ? replies : { ...replies, [sendTarget]: reply }));
            }
          }
          return;
        }
        let stickerSent = false;
        if (stagedSticker && replyPlan.carrier === "sticker") {
          void session.readOnInteraction(accountId, threadId);
          const outcome = await params.sendStagedSticker(accountId, sendTarget, threadId, stagedSticker, stickerQuote, stickerQuoteLabel);
          stickerSent = outcome.sent;
          if (!stickerSent) {
            if (batch) connection.attachmentDrafts.finish(batch, false);
            if (stickerQuote && reply) {
              restoreUnsentReplyState(
                params,
                mounted,
                clearedReply,
                sendTarget,
                accountId,
                threadId,
                reply,
                { quoteSubmitted: false, quoteRefused: Boolean(outcome.quoteRefused) },
                false,
              );
            }
            return;
          }
        }
        const current = batch ? connection.attachmentDrafts.finish(batch, true) : true;
        if (stagedSticker && replyPlan.carrier !== "sticker") {
          void session.readOnInteraction(accountId, threadId);
          const outcome = await params.sendStagedSticker(accountId, sendTarget, threadId, stagedSticker);
          stickerSent = outcome.sent;
          if (stickerSent && outcome.quotedMessageId) {
            clearSentReplyState(params, mounted, sendTarget, accountId, threadId, outcome.quotedMessageId);
          }
        }
        if (stagedCard) await params.sendStagedContactCard(accountId, sendTarget, threadId, stagedCard);
        if (current && batch && outbox) {
          void session.readOnInteraction(batch.account, batch.thread);
          const batchResult = await sendAttachmentBatch(outbox, batch, mediaReply);
          if (mediaReply && reply) {
            restoreUnsentReplyState(params, mounted, clearedReply, sendTarget, batch.account, batch.thread, reply, batchResult, true);
          }
        }
        const textAccepted = didTextAccept(session, beforeTextSendKeys);
        const mediaAccepted = current && batch !== null && didMediaAccept(outbox, beforeMediaKeys);
        const stickerAccepted = stickerSent && !params.stickerDraftsNow.current[sendTarget]?.error;
        const cardAccepted = !!stagedCard && !params.contactCardDraftsNow.current[sendTarget]?.error;
        if (mounted.current && (textAccepted || mediaAccepted || stickerAccepted || cardAccepted)) {
          params.onSupportMessageSent();
        }
      })
      .catch((error) => {
        if (batch) connection.attachmentDrafts.finish(batch, false);
        if (mounted.current) params.setAttachmentSendError({ target: sendTarget, message: readableError(error) });
      });
  };
}
