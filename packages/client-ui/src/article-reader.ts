// Loading one Official Account article for the reader view. The daemon fetches and converts
// the page; this keeps which request is current, so a late answer never replaces a newer
// one and closing stops the request.
import {
  NativeApiError,
  WECHAT_APP_SUBTYPE,
  WECHAT_MESSAGE_TYPE,
  type MessageArticle,
  type NativeMessage,
  type NativeWeChatClient,
} from "@agent-wechat/shared";

/** The only host the daemon reads articles from. */
const ARTICLE_HOST = "mp.weixin.qq.com";

/** Whether an http(s) URL points at an Official Account article the daemon can read. */
export function isArticleUrl(raw: string | null | undefined): boolean {
  if (!raw) return false;
  try {
    const url = new URL(raw);
    return ["http:", "https:"].includes(url.protocol) && url.hostname === ARTICLE_HOST && !url.port && !url.username && !url.password;
  } catch {
    return false;
  }
}

/**
 * Whether a saved message's own link card points at an article the daemon can read. A
 * Channels card and a recalled message have none.
 */
export function isArticleLink(message: Pick<NativeMessage, "type" | "appMessageType" | "link" | "recall">): boolean {
  if (message.type !== WECHAT_MESSAGE_TYPE.APP || message.recall || !message.link?.url) return false;
  if (message.appMessageType === WECHAT_APP_SUBTYPE.CHANNELS_CARD || message.appMessageType === WECHAT_APP_SUBTYPE.CHANNELS_VIDEO) return false;
  return isArticleUrl(message.link.url);
}

/** Why an article could not be shown. */
export type ArticleProblem =
  /** The message has no article link. */
  | "not_article"
  /** The page has no article: removed, behind a verification page, or not reachable. */
  | "unavailable"
  /** WeChat refused to open the page for this account. */
  | "refused"
  /** WeChat redirected the read to its blocked-page notice. */
  | "blocked"
  /** The account has to sign in again. */
  | "signed_out"
  /** The account's session can't be used right now. */
  | "offline"
  | "failed";

/** The reason behind a failed read, from the code the daemon answered with. */
export function articleProblem(error: unknown): ArticleProblem {
  if (!(error instanceof NativeApiError)) return "failed";
  switch (error.code) {
    case "article_link_required":
      return "not_article";
    case "article_unavailable":
      return "unavailable";
    case "article_upstream_rejected":
      return "refused";
    case "article_blocked":
      return "blocked";
    case "auth_required":
      return "signed_out";
    default:
      return error.status === 503 ? "offline" : "failed";
  }
}

/** The saved message, favorite, or Moments post whose article is read. */
export type ArticleSource =
  | { kind?: "message"; accountId: string; messageId: string; itemIndex?: number }
  | { kind: "favorite"; accountId: string; favoriteId: number }
  | { kind: "moment"; accountId: string; momentId: string };

export type ArticleReaderClient = Pick<NativeWeChatClient, "messageArticle"> & {
  favoriteArticle?: (accountId: string, favoriteId: number, signal?: AbortSignal) => Promise<MessageArticle>;
  momentArticle?: (accountId: string, momentId: string, signal?: AbortSignal) => Promise<MessageArticle>;
  request?: <T>(path: string, init?: RequestInit, timeoutMs?: number) => Promise<T>;
};

export type ArticleView =
  | { status: "closed" }
  | { status: "loading"; source: ArticleSource }
  | { status: "ready"; source: ArticleSource; article: MessageArticle }
  | { status: "failed"; source: ArticleSource; problem: ArticleProblem };

const ARTICLE_REQUEST_TIMEOUT_MS = 120_000;

export class ArticleReader {
  private readonly client: ArticleReaderClient;
  private readonly listeners = new Set<() => void>();
  private value: ArticleView = { status: "closed" };
  private current?: AbortController;

  constructor(client: ArticleReaderClient) {
    this.client = client;
  }

  readonly subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  readonly snapshot = () => this.value;

  /** Read a message, favorite, or Moments post's article. An earlier read still in flight is stopped and ignored. */
  open(source: ArticleSource) {
    this.current?.abort();
    const request = new AbortController();
    this.current = request;
    this.set({ status: "loading", source });
    void this.fetchArticle(source, request.signal).then(
      (article) => {
        if (this.current === request) this.set({ status: "ready", source, article });
      },
      (error: unknown) => {
        if (this.current === request) this.set({ status: "failed", source, problem: articleProblem(error) });
      },
    );
  }

  private fetchArticle(source: ArticleSource, signal: AbortSignal): Promise<MessageArticle> {
    if (source.kind === "favorite") {
      if (typeof this.client.favoriteArticle === "function") {
        return this.client.favoriteArticle(source.accountId, source.favoriteId, signal);
      }
      if (typeof this.client.request === "function") {
        return this.client.request<MessageArticle>(
          `v1/accounts/${encodeURIComponent(source.accountId)}/favorites/${source.favoriteId}/article`,
          { signal },
          ARTICLE_REQUEST_TIMEOUT_MS,
        );
      }
      return Promise.reject(new NativeApiError(404, "not_found"));
    }
    if (source.kind === "moment") {
      if (typeof this.client.momentArticle === "function") {
        return this.client.momentArticle(source.accountId, source.momentId, signal);
      }
      if (typeof this.client.request === "function") {
        return this.client.request<MessageArticle>(
          `v1/accounts/${encodeURIComponent(source.accountId)}/moments/${encodeURIComponent(source.momentId)}/article`,
          { signal },
          ARTICLE_REQUEST_TIMEOUT_MS,
        );
      }
      return Promise.reject(new NativeApiError(404, "not_found"));
    }
    if (source.itemIndex != null) {
      return this.client.messageArticle(source.accountId, source.messageId, { item: source.itemIndex, signal });
    }
    return this.client.messageArticle(source.accountId, source.messageId, signal);
  }

  /** Read the same article again after a failure. */
  retry() {
    if (this.value.status === "failed") this.open(this.value.source);
  }

  /** Stop any read in flight and forget the article. */
  close() {
    this.current?.abort();
    this.current = undefined;
    this.set({ status: "closed" });
  }

  private set(value: ArticleView) {
    this.value = value;
    for (const listener of this.listeners) listener();
  }
}
