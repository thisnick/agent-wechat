import { NativeApiError, type NativeSendIntent, type NativeThreadMessage, type QuoteSendReference, type TextMentions } from "@agent-wechat/shared";
import { isDefiniteRetrySubmissionRefusal } from "./admission-errors.ts";
import { t } from "./i18n.ts";
import { readableError } from "./readable-error.ts";

export type PendingSend = {
  key: string;
  text: string;
  threadId: string;
  quote?: QuoteSendReference;
  quotePreview?: NativeThreadMessage;
  mentions?: TextMentions;
  intent?: NativeSendIntent;
  uncertain?: boolean;
  failed?: boolean;
  /** True after a `404 not_found` status check confirmed the hub has no record for this key. */
  retrySubmission?: boolean;
  dismissed?: boolean;
  error?: string;
};

export function sendTextOptions(send: Pick<PendingSend, "quote" | "mentions">): { quote?: QuoteSendReference; mentions?: TextMentions } | undefined {
  return send.quote || send.mentions ? { ...(send.quote && { quote: send.quote }), ...(send.mentions && { mentions: send.mentions }) } : undefined;
}

export function shouldCheckPendingSendOnActivate(send: PendingSend): boolean {
  return Boolean(send.intent || send.uncertain || send.retrySubmission || !send.failed);
}

export function canRetryPendingSend(send: PendingSend): boolean {
  return !send.intent && !send.uncertain && Boolean(send.retrySubmission);
}

export function canDismissPendingSend(send: PendingSend): boolean {
  return Boolean(send.uncertain || send.failed || ["failed", "rejected", "cancelled", "needs_review"].includes(send.intent?.state ?? ""));
}

export function markSendNotReceived(sends: readonly PendingSend[], key: string): PendingSend[] {
  return sends.map((send) =>
    send.key === key ? { ...send, uncertain: false, failed: true, retrySubmission: true, error: t("session.sendNotReceivedTryAgain") } : send,
  );
}

export function markSendCheckError(sends: readonly PendingSend[], key: string, error: unknown): PendingSend[] {
  return sends.map((send) => (send.key === key ? { ...send, uncertain: true, failed: false, retrySubmission: undefined, error: readableError(error) } : send));
}

export function markSendRetrying(sends: readonly PendingSend[], key: string): PendingSend[] {
  return sends.map((entry) => (entry.key === key ? { ...entry, uncertain: false, failed: false, retrySubmission: undefined, error: undefined } : entry));
}

export function markSendRetryOutcome(sends: readonly PendingSend[], key: string, error: unknown): { sends: PendingSend[]; definiteRefusal: boolean } {
  const definiteRefusal = isDefiniteRetrySubmissionRefusal(error, "text");
  return {
    definiteRefusal,
    sends: sends.map((entry) =>
      entry.key === key
        ? {
            ...entry,
            uncertain: !definiteRefusal,
            failed: definiteRefusal,
            retrySubmission: undefined,
            error: readableError(error),
          }
        : entry,
    ),
  };
}

export function invalidatesAllMentionPermission(error: unknown): boolean {
  return error instanceof NativeApiError && ["mention_all_forbidden", "mention_all_permission_unavailable"].includes(error.code);
}

/**
 * A changed send as it should be stored. Another tab may have dismissed it, which a status
 * check in this tab doesn't undo. Only submitting it again does.
 */
export function keepDismissal(stored: PendingSend | null | undefined, send: PendingSend | null): PendingSend | null {
  const submitting = send && !send.intent && !send.uncertain && !send.failed;
  return send && stored?.dismissed && !submitting ? { ...send, dismissed: true } : send;
}
