import { useEffect, useMemo, useRef, useState } from "react";
import type { FollowOfficialAccountRequest, NativeContact, NativeContactRequest, OfficialAccount, OfficialAccountSearchResult } from "@agent-wechat/shared";
import { ArticleReaderDialog } from "./article-reader.tsx";
import type { Connection } from "./connection.ts";
import type { RequestSelection } from "./contact-requests.tsx";
import { router } from "./router.ts";
import { OmniOfficialAccountPreviewDialog } from "./omni-search/omni-oa-preview-dialog.tsx";
import { OmniSearchDialog } from "./omni-search/omni-search-dialog.tsx";
import { OmniWechatCache, type OmniArticleSelection } from "./omni-search/omni-search-types.ts";
import {
  contactsMembershipSignature,
  nextOmniContactSendEvent,
  officialAccountsMembershipSignature,
  requestsListSignature,
  type OmniContactSendEvent,
} from "./omni-search/omni-wechat-sync.ts";
export { nextOmniContactSendEvent, type OmniContactSendEvent };

/**
 * Account-scoped host mounting OmniSearch alongside its in-place Saved Article
 * reader and unfollowed Official Account preview/follow dialog so `main.tsx`
 * stays small and isolated from search modal state.
 *
 * Also invalidates the session-scoped `OmniWechatCache` whenever contacts,
 * friend requests, or Official Account follow state change — even while the
 * search dialog is closed.
 */
export function OmniSearchHost({
  connection,
  account,
  here,
  scope,
  connected = true,
  requests,
  contacts = [],
  officialAccounts = [],
  officialAccountsVersion = 0,
  contactSendEvent,
  suspended,
  wechatCache,
  onFollowOfficialAccount,
  close,
  open,
  review,
}: {
  connection: Connection;
  account: string;
  here: { server: string; account: string };
  scope: string | null;
  connected?: boolean;
  requests: NativeContactRequest[];
  contacts?: NativeContact[];
  officialAccounts?: OfficialAccount[];
  officialAccountsVersion?: number;
  contactSendEvent?: OmniContactSendEvent;
  suspended: boolean;
  /** Optional injected cache instance for tests; defaults to a host-owned session cache. */
  wechatCache?: OmniWechatCache;
  onFollowOfficialAccount: (input: FollowOfficialAccountRequest, idempotencyKey?: string) => Promise<string | null>;
  close: () => void;
  open: (thread: string, message?: string) => void;
  review: (selection: RequestSelection) => void;
}) {
  const wechatCacheRef = useRef<OmniWechatCache | null>(wechatCache ?? null);
  if (wechatCache) {
    wechatCacheRef.current = wechatCache;
  } else if (!wechatCacheRef.current) {
    wechatCacheRef.current = new OmniWechatCache();
  }
  const cache = wechatCacheRef.current;

  const [articleSelection, setArticleSelection] = useState<OmniArticleSelection | null>(null);
  const [oaPreview, setOaPreview] = useState<OfficialAccountSearchResult | null>(null);

  // Invalidate cached On WeChat results on account relationship events even while closed.
  useEffect(() => {
    const offEvent = connection.session.onEvent?.((event, eventAccount) => {
      if (eventAccount !== account) return;
      if (event.kind === "friend_request.updated") {
        cache.clearAccountTarget(account, "person");
      } else if (event.kind === "contact.updated" || (event.kind === "metadata.changed" && event.data.kind === "contacts")) {
        cache.clearAccount(account);
      }
    });
    const offGap = connection.session.onEventGap?.((gapAccount) => {
      if (gapAccount === account) cache.clearAccount(account);
    });
    const offSignOut = connection.session.onSignedOut?.((signedOutAccount) => {
      if (signedOutAccount === account) cache.clearAccount(account);
    });
    return () => {
      offEvent?.();
      offGap?.();
      offSignOut?.();
    };
  }, [connection, account, cache]);

  // Also invalidate when client-side lists or Official Account follow/unfollow actions change.
  const requestsSig = useMemo(() => requestsListSignature(requests), [requests]);
  const contactsSig = useMemo(() => contactsMembershipSignature(contacts), [contacts]);
  const officialAccountsSig = useMemo(() => officialAccountsMembershipSignature(officialAccounts), [officialAccounts]);
  const prevStateRef = useRef({
    account,
    requestsSig,
    contactsSig,
    officialAccountsSig,
    officialAccountsVersion,
  });

  useEffect(() => {
    const prev = prevStateRef.current;
    prevStateRef.current = {
      account,
      requestsSig,
      contactsSig,
      officialAccountsSig,
      officialAccountsVersion,
    };
    if (prev.account !== account) return;
    if (prev.requestsSig !== requestsSig) {
      cache.clearAccountTarget(account, "person");
    }
    if (prev.contactsSig !== contactsSig) {
      cache.clearAccount(account);
    }
    if (prev.officialAccountsSig !== officialAccountsSig || prev.officialAccountsVersion !== officialAccountsVersion) {
      cache.clearAccountTarget(account, "official_account");
    }
  }, [account, cache, requestsSig, contactsSig, officialAccountsSig, officialAccountsVersion]);

  return (
    <>
      {scope !== null && (
        <OmniSearchDialog
          connection={connection}
          account={account}
          here={here}
          initialScope={scope}
          connected={connected}
          requests={requests}
          contacts={contacts}
          suspended={suspended}
          contactSendEvent={contactSendEvent}
          wechatCache={cache}
          close={close}
          open={open}
          review={review}
          openArticle={setArticleSelection}
          previewOfficialAccount={setOaPreview}
        />
      )}

      {articleSelection && (
        <ArticleReaderDialog
          source={{
            kind: "message",
            accountId: account,
            messageId: articleSelection.messageId,
            itemIndex: articleSelection.item.index,
          }}
          fallbackTitle={articleSelection.item.title}
          fallbackSource={articleSelection.accountName}
          fallbackUrl={articleSelection.item.url}
          connection={connection}
          close={() => setArticleSelection(null)}
        />
      )}

      {oaPreview && (
        <OmniOfficialAccountPreviewDialog
          match={oaPreview}
          onFollow={async (input, idempotencyKey) => {
            const canonical = await onFollowOfficialAccount(input, idempotencyKey);
            cache.clearAccountTarget(account, "official_account");
            return canonical;
          }}
          onOpenExisting={(id) => router.push({ name: "official-account", ...here, officialAccount: id })}
          onClose={() => setOaPreview(null)}
        />
      )}
    </>
  );
}
