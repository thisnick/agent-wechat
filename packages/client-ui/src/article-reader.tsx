import { useEffect, useState, useSyncExternalStore } from "react";
import { ArrowUpRight, Check, Copy } from "lucide-react";
import type { ArticleMedia, MessageArticle, NativeMessage } from "@agent-wechat/shared";
import { webAddress } from "./article-markdown.ts";
import { ArticleMarkdown } from "./article-markdown-view.tsx";
import { type ArticleProblem, ArticleReader, type ArticleSource } from "./article-reader.ts";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { formatLocale, t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { Icon } from "./ui.tsx";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import "./article-reader.css";

function problemText(problem: ArticleProblem, hasOriginal: boolean): string {
  switch (problem) {
    case "not_article":
      return t("articleReader.notArticle");
    case "unavailable":
      return t("articleReader.unavailable");
    case "refused":
      return t("articleReader.refused");
    case "blocked":
      return hasOriginal ? t("articleReader.blocked") : t("articleReader.blockedNoLink");
    case "signed_out":
      return t("articleReader.signedOut");
    case "offline":
      return t("articleReader.offline");
    case "failed":
      return t("articleReader.failed");
  }
}

/** Reading again can't help when the message has no article, WeChat blocked the page, or the account must sign in. */
const canRetry = (problem: ArticleProblem) => problem !== "not_article" && problem !== "blocked" && problem !== "signed_out";

function publishedOn(value: string | undefined): string | null {
  const time = value ? new Date(value) : null;
  if (!time || Number.isNaN(time.getTime())) return null;
  return time.toLocaleString(formatLocale(), { dateStyle: "medium", timeStyle: "short" });
}

export type ArticleReaderDialogProps =
  | { message: NativeMessage; connection: Connection; close: () => void }
  | {
      source: ArticleSource;
      fallbackTitle?: string | null;
      fallbackSource?: string | null;
      fallbackUrl?: string | null;
      connection: Connection;
      close: () => void;
    };

/**
 * An Official Account article shown in the app (from a chat message, Favorite, or Moments post).
 * The daemon reads the page and returns Markdown; this view never loads the page itself.
 * Closing it stops a read in flight.
 */
export function ArticleReaderDialog(props: ArticleReaderDialogProps) {
  const { connection, close } = props;
  const source: ArticleSource = "message" in props ? { kind: "message", accountId: props.message.accountId, messageId: props.message.id } : props.source;
  const fallbackTitle = "message" in props ? props.message.link?.title : props.fallbackTitle;
  const fallbackSource = "message" in props ? props.message.link?.sourceName : props.fallbackSource;
  const fallbackUrl = "message" in props ? props.message.link?.url : props.fallbackUrl;

  const [copied, setCopied] = useState(false);
  const [reader] = useState(() => new ArticleReader(connection.session.client));
  const view = useSyncExternalStore(reader.subscribe, reader.snapshot);
  const sourceKind = source.kind ?? "message";
  const sourceAccountId = source.accountId;
  const sourceTargetId = source.kind === "favorite" ? source.favoriteId : source.kind === "moment" ? source.momentId : source.messageId;
  const sourceItemIndex = source.kind === "favorite" || source.kind === "moment" ? undefined : source.itemIndex;

  useEffect(() => {
    const next: ArticleSource =
      sourceKind === "message"
        ? {
            kind: "message",
            accountId: sourceAccountId,
            messageId: String(sourceTargetId),
            ...(sourceItemIndex != null ? { itemIndex: sourceItemIndex } : {}),
          }
        : sourceKind === "favorite"
          ? { kind: "favorite", accountId: sourceAccountId, favoriteId: Number(sourceTargetId) }
          : { kind: "moment", accountId: sourceAccountId, momentId: String(sourceTargetId) };
    reader.open(next);
    return () => reader.close();
  }, [reader, sourceKind, sourceAccountId, sourceTargetId, sourceItemIndex]);
  const article = view.status === "ready" ? view.article : null;
  const cardTitle = fallbackTitle?.trim() || t("articleReader.label");
  const title = article?.title.trim() || cardTitle;
  const original = webAddress(article?.url ?? fallbackUrl ?? "");
  const promoteOriginal = view.status === "failed" && view.problem === "blocked" && Boolean(original);
  return (
    <Dialog className="article-dialog" size="xl" padded={false} label={title} busy={view.status === "loading"} onClose={close}>
      <ModalHeader
        className="article-bar"
        title={emojiText(article?.accountName?.trim() || fallbackSource?.trim() || t("articleReader.label"))}
        actions={
          original ? (
            <>
              <button
                type="button"
                className="article-copy"
                aria-label={copied ? t("messageActions.copied") : t("articleReader.copyLink")}
                onClick={() => {
                  void navigator.clipboard
                    .writeText(original)
                    .then(() => {
                      setCopied(true);
                      setTimeout(() => setCopied(false), 1800);
                    })
                    .catch(() => {});
                }}
              >
                {copied ? <Check aria-hidden="true" size={14} /> : <Copy aria-hidden="true" size={14} />}
                <span>{copied ? t("messageActions.copied") : t("articleReader.copyLink")}</span>
              </button>
              {!promoteOriginal && (
                <a className="article-original" href={original} target="_blank" rel="noopener noreferrer">
                  {t("articleReader.openOriginal")}
                  <ArrowUpRight aria-hidden="true" size={14} />
                </a>
              )}
            </>
          ) : undefined
        }
        onClose={close}
        closeLabel={t("contactsUi.close")}
      />
      {article ? (
        <ArticleContent article={article} title={title} />
      ) : view.status === "failed" ? (
        <div key="failed" className="article-status" role="alert">
          <Icon name="alert" />
          <strong>{emojiText(cardTitle)}</strong>
          <p>{problemText(view.problem, Boolean(original))}</p>
          {promoteOriginal && original ? (
            <a className="article-open-primary" href={original} target="_blank" rel="noopener noreferrer">
              {t("articleReader.openOriginal")}
              <ArrowUpRight aria-hidden="true" size={14} />
            </a>
          ) : (
            canRetry(view.problem) && (
              <button type="button" className="secondary" onClick={() => reader.retry()}>
                {t("articleReader.tryAgain")}
              </button>
            )
          )}
        </div>
      ) : (
        <div key="loading" className="article-status" role="status">
          <Spinner size="md" />
          <strong>{emojiText(cardTitle)}</strong>
          <p>{t("articleReader.loading")}</p>
        </div>
      )}
    </Dialog>
  );
}

function mediaKindLabel(item: ArticleMedia): string {
  switch (item.kind) {
    case "image":
      return t("articleReader.mediaImage");
    case "video":
      return t("articleReader.mediaVideo");
    case "audio":
      return t("articleReader.mediaAudio");
  }
}

function ArticleMediaList({ media }: { media: ArticleMedia[] }) {
  return (
    <div className="article-body">
      <p>{t("articleReader.mediaOnly")}</p>
      <ul>
        {media.map((item, index) => {
          const href = item.url ? webAddress(item.url) : null;
          const detail = item.title?.trim() || item.alt?.trim() || "";
          const kind = mediaKindLabel(item);
          const label = detail ? `${kind}: ${detail}` : kind;
          return (
            <li key={`${item.kind}-${item.sourceKind}-${item.url ?? item.mediaId ?? index}`}>
              {href ? (
                <a href={href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
                  {emojiText(label)}
                </a>
              ) : (
                <span>{emojiText(label)}</span>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function ArticleContent({ article, title }: { article: MessageArticle; title: string }) {
  const published = publishedOn(article.publishedAt);
  const accountName = article.accountName?.trim() || "";
  const author = article.author?.trim() || "";
  const byline = [accountName, author && author !== accountName ? author : ""].filter(Boolean);
  const hasMarkdown = article.markdown.trim().length > 0;
  const media = article.media ?? [];
  return (
    <div className="article-scroll">
      <article className="article-page">
        <h3 className="article-title">{emojiText(title)}</h3>
        {(byline.length > 0 || published) && (
          <p className="article-byline">
            {byline.map((name) => (
              <span key={name}>{emojiText(name)}</span>
            ))}
            {published && <time dateTime={article.publishedAt}>{published}</time>}
          </p>
        )}
        {hasMarkdown ? (
          <ArticleMarkdown markdown={article.markdown} />
        ) : media.length > 0 ? (
          <ArticleMediaList media={media} />
        ) : (
          <div className="article-body">
            <p>{t("articleReader.unavailable")}</p>
          </div>
        )}
      </article>
    </div>
  );
}
