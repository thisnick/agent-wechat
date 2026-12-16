import { useEffect, useRef, useState } from "react";
import { NativeApiError, type QuoteSendReference } from "@agent-wechat/shared";
import { isDefiniteAdmissionRefusal, isMediaQuoteRefusalCode } from "./admission-errors.ts";
import type { Connection } from "./connection.ts";
import { shouldResetStickerSendKey, stickerAttemptQuoteMismatch, type StickerSendOutcome } from "./composer-reply.ts";
import { readableError, type HubSession } from "./session.ts";
import { waitStickerJob, type StickerDraft } from "./stickers.tsx";
import { waitContactCardSend } from "./contact-cards.tsx";
import { shouldResetContactCardSendKey, type ContactCardDraft } from "./contact-card-helpers.ts";

/**
 * Stickers staged in the composer, by draft key (`account:conversation`), and sending one.
 * `stickerDraftsNow` is the latest value, for code that runs after an await.
 */
export function useStickerDrafts(session: HubSession) {
  const [stickerDrafts, setStickerDrafts] = useState<Record<string, StickerDraft>>({});
  const stickerDraftsNow = useRef(stickerDrafts);
  function putSticker(target: string, draft?: StickerDraft) {
    const next = { ...stickerDraftsNow.current };
    if (draft) next[target] = draft;
    else delete next[target];
    stickerDraftsNow.current = next;
    setStickerDrafts(next);
  }
  async function sendStagedSticker(
    account: string,
    target: string,
    conversation: string,
    draft: StickerDraft,
    quote?: QuoteSendReference,
    quoteLabel?: string,
  ): Promise<StickerSendOutcome> {
    if (stickerDraftsNow.current[target]?.key !== draft.key || stickerDraftsNow.current[target]?.busy) return { sent: false };
    const mismatch = stickerAttemptQuoteMismatch(draft, quote);
    if (mismatch) {
      putSticker(target, { ...draft, busy: false, error: mismatch });
      return { sent: false };
    }
    const boundQuote: QuoteSendReference | null = draft.attemptedQuote !== undefined ? draft.attemptedQuote : (quote ?? null);
    const boundLabel = draft.attemptedQuote !== undefined ? draft.attemptedQuoteLabel : quote ? quoteLabel : undefined;
    putSticker(target, { ...draft, attemptedQuote: boundQuote, attemptedQuoteLabel: boundLabel, busy: true, error: undefined });
    let hadJobId = !!draft.jobId;
    try {
      const job = draft.jobId
        ? await session.client.job(account, draft.jobId)
        : await session.client.sendSticker(
            account,
            { kind: "sticker", threadId: conversation, source: draft.source, ...(boundQuote ? { quote: boundQuote } : {}) },
            draft.key,
          );
      hadJobId = true;
      if (stickerDraftsNow.current[target]?.key === draft.key) {
        putSticker(target, { ...draft, attemptedQuote: boundQuote, attemptedQuoteLabel: boundLabel, busy: true, jobId: job.id });
      }
      await waitStickerJob(session.client, account, job);
      if (stickerDraftsNow.current[target]?.key === draft.key) putSticker(target);
      return { sent: true, quotedMessageId: boundQuote?.messageId };
    } catch (error) {
      const current = stickerDraftsNow.current[target];
      if (current?.key === draft.key) {
        if (shouldResetStickerSendKey(error, hadJobId)) {
          putSticker(target, {
            ...current,
            key: crypto.randomUUID(),
            jobId: undefined,
            attemptedQuote: undefined,
            attemptedQuoteLabel: undefined,
            busy: false,
            error: readableError(error),
          });
        } else {
          putSticker(target, { ...current, attemptedQuote: boundQuote, attemptedQuoteLabel: boundLabel, busy: false, error: readableError(error) });
        }
      }
      const quoteRefused = !hadJobId && isDefiniteAdmissionRefusal(error) && error instanceof NativeApiError && isMediaQuoteRefusalCode(error.code);
      return { sent: false, quoteRefused };
    }
  }
  return { stickerDrafts, stickerDraftsNow, putSticker, sendStagedSticker };
}

/**
 * Contact cards staged in the composer, by draft key, and sending one. A send in progress
 * is abandoned when the account or connection changes.
 */
export function useContactCardDrafts(session: HubSession, activeAccount: string | null, connection: Connection) {
  const [contactCardDrafts, setContactCardDrafts] = useState<Record<string, ContactCardDraft>>({});
  const contactCardDraftsNow = useRef(contactCardDrafts);
  const cardSendAbort = useRef<AbortController | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    cardSendAbort.current = controller;
    return () => {
      controller.abort();
    };
  }, [activeAccount, connection]);
  function putContactCard(target: string, draft?: ContactCardDraft) {
    const next = { ...contactCardDraftsNow.current };
    if (draft) next[target] = draft;
    else delete next[target];
    contactCardDraftsNow.current = next;
    setContactCardDrafts(next);
  }
  async function sendStagedContactCard(account: string, target: string, conversation: string, draft: ContactCardDraft) {
    if (contactCardDraftsNow.current[target]?.key !== draft.key || contactCardDraftsNow.current[target]?.busy) return;
    const signal = cardSendAbort.current?.signal;
    putContactCard(target, { ...draft, busy: true, error: undefined });
    let hadSendId = !!draft.sendId;
    try {
      const intent = draft.sendId
        ? await session.client.send(account, draft.sendId, signal)
        : await session.client.sendContactCard(account, { kind: "contact_card", threadId: conversation, contactId: draft.contactId }, draft.key, signal);
      hadSendId = true;
      if (contactCardDraftsNow.current[target]?.key === draft.key) {
        putContactCard(target, { ...draft, busy: true, sendId: intent.id });
      }
      await waitContactCardSend(session.client, account, intent, signal);
      if (signal?.aborted) return;
      if (contactCardDraftsNow.current[target]?.key === draft.key) putContactCard(target);
      if (session.snapshot().account === account) void session.refresh().catch(() => {});
    } catch (error) {
      const current = contactCardDraftsNow.current[target];
      if (current?.key === draft.key) {
        if (signal?.aborted) {
          putContactCard(target, { ...current, busy: false });
        } else if (shouldResetContactCardSendKey(error, hadSendId)) {
          putContactCard(target, {
            ...current,
            key: crypto.randomUUID(),
            sendId: undefined,
            busy: false,
            error: readableError(error),
          });
        } else {
          putContactCard(target, { ...current, busy: false, error: readableError(error) });
        }
      }
    }
  }
  return { contactCardDrafts, contactCardDraftsNow, putContactCard, sendStagedContactCard };
}
