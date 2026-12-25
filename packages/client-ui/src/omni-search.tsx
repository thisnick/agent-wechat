import { useRef, useState } from "react";
import type { FollowOfficialAccountRequest, NativeContactRequest, OfficialAccountSearchResult } from "@agent-wechat/shared";
import { ArticleReaderDialog } from "./article-reader.tsx";
import type { Connection } from "./connection.ts";
import type { RequestSelection } from "./contact-requests.tsx";
import { router } from "./router.ts";
import { OmniOfficialAccountPreviewDialog } from "./omni-search/omni-oa-preview-dialog.tsx";
import { OmniSearchDialog } from "./omni-search/omni-search-dialog.tsx";
import { OmniWechatCache, type OmniArticleSelection } from "./omni-search/omni-search-types.ts";

/**
 * Account-scoped host mounting OmniSearch alongside its in-place Saved Article
 * reader and unfollowed Official Account preview/follow dialog so `main.tsx`
 * stays small and isolated from search modal state.
 */
export function OmniSearchHost({
  connection,
  account,
  here,
  scope,
  requests,
  suspended,
  onFollowOfficialAccount,
  close,
  open,
  review,
}: {
  connection: Connection;
  account: string;
  here: { server: string; account: string };
  scope: string | null;
  requests: NativeContactRequest[];
  suspended: boolean;
  onFollowOfficialAccount: (input: FollowOfficialAccountRequest, idempotencyKey?: string) => Promise<string | null>;
  close: () => void;
  open: (thread: string, message?: string) => void;
  review: (selection: RequestSelection) => void;
}) {
  const wechatCacheRef = useRef<OmniWechatCache | null>(null);
  if (!wechatCacheRef.current) {
    wechatCacheRef.current = new OmniWechatCache();
  }
  const [articleSelection, setArticleSelection] = useState<OmniArticleSelection | null>(null);
  const [oaPreview, setOaPreview] = useState<OfficialAccountSearchResult | null>(null);

  return (
    <>
      {scope !== null && (
        <OmniSearchDialog
          connection={connection}
          account={account}
          here={here}
          initialScope={scope}
          requests={requests}
          suspended={suspended}
          wechatCache={wechatCacheRef.current}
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
            wechatCacheRef.current?.clearAccount(account);
            return canonical;
          }}
          onOpenExisting={(id) => router.push({ name: "official-account", ...here, officialAccount: id })}
          onClose={() => setOaPreview(null)}
        />
      )}
    </>
  );
}

export { OmniSearchDialog as OmniSearch };
