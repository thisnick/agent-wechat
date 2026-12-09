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

/**
 * Whether a saved message's own link card points at an article the daemon can read. A
 * Channels card and a recalled message have none.
 */
export function isArticleLink(message: Pick<NativeMessage, "type" | "appMessageType" | "link" | "recall">): boolean {
  if (message.type !== WECHAT_MESSAGE_TYPE.APP || message.recall || !message.link?.url) return false;
  if (message.appMessageType === WECHAT_APP_SUBTYPE.CHANNELS_CARD || message.appMessageType === WECHAT_APP_SUBTYPE.CHANNELS_VIDEO) return false;
  try {
    const url = new URL(message.link.url);
    return ["http:", "https:"].includes(url.protocol) && url.hostname === ARTICLE_HOST && !url.port && !url.username && !url.password;
  } catch {
    return false;
  }
}

/** Why an article could not be shown. */
export type ArticleProblem =
  /** The message has no article link. */
  | "not_article"
  /** The page has no article: removed, behind a verification page, or not reachable. */
  | "unavailable"
  /** WeChat refused to open the page for this account. */
  | "refused"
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
    case "auth_required":
      return "signed_out";
    default:
      return error.status === 503 ? "offline" : "failed";
  }
}

/** The saved message whose article is read. */
export type ArticleSource = { accountId: string; messageId: string };

export type ArticleView =
  | { status: "closed" }
  | { status: "loading"; source: ArticleSource }
  | { status: "ready"; source: ArticleSource; article: MessageArticle }
  | { status: "failed"; source: ArticleSource; problem: ArticleProblem };

export class ArticleReader {
  private readonly client: Pick<NativeWeChatClient, "messageArticle">;
  private readonly listeners = new Set<() => void>();
  private value: ArticleView = { status: "closed" };
  private current?: AbortController;

  constructor(client: Pick<NativeWeChatClient, "messageArticle">) {
    this.client = client;
  }

  readonly subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  readonly snapshot = () => this.value;

  /** Read a message's article. An earlier read still in flight is stopped and ignored. */
  open(source: ArticleSource) {
    this.current?.abort();
    const request = new AbortController();
    this.current = request;
    this.set({ status: "loading", source });
    void this.client.messageArticle(source.accountId, source.messageId, request.signal).then(
      (article) => {
        if (this.current === request) this.set({ status: "ready", source, article });
      },
      (error: unknown) => {
        if (this.current === request) this.set({ status: "failed", source, problem: articleProblem(error) });
      },
    );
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
