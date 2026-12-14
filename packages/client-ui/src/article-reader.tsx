import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { ArrowUpRight, Check, Copy } from "lucide-react";
import type { MessageArticle, NativeMessage } from "@agent-wechat/shared";
import { webAddress } from "./article-markdown.ts";
import { ArticleMarkdown } from "./article-markdown-view.tsx";
import { type ArticleProblem, ArticleReader, type ArticleSource } from "./article-reader.ts";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { formatLocale, t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { Icon } from "./ui.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import "./article-reader.css";

function problemText(problem: ArticleProblem): string {
  switch (problem) {
    case "not_article":
      return t("articleReader.notArticle");
    case "unavailable":
      return t("articleReader.unavailable");
    case "refused":
      return t("articleReader.refused");
    case "signed_out":
      return t("articleReader.signedOut");
    case "offline":
      return t("articleReader.offline");
    case "failed":
      return t("articleReader.failed");
  }
}

/** Reading again can't help when the message has no article or the account must sign in. */
const canRetry = (problem: ArticleProblem) => problem !== "not_article" && problem !== "signed_out";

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

  const dialog = useRef<HTMLDialogElement>(null);
  const backdropDown = useRef(false);
  const [copied, setCopied] = useState(false);
  const [reader] = useState(() => new ArticleReader(connection.session.client));
  const view = useSyncExternalStore(reader.subscribe, reader.snapshot);
  const sourceKind = source.kind ?? "message";
  const sourceAccountId = source.accountId;
  const sourceTargetId = source.kind === "favorite" ? source.favoriteId : source.kind === "moment" ? source.momentId : source.messageId;

  useEffect(() => {
    const next: ArticleSource =
      sourceKind === "message"
        ? { kind: "message", accountId: sourceAccountId, messageId: String(sourceTargetId) }
        : sourceKind === "favorite"
          ? { kind: "favorite", accountId: sourceAccountId, favoriteId: Number(sourceTargetId) }
          : { kind: "moment", accountId: sourceAccountId, momentId: String(sourceTargetId) };
    reader.open(next);
    return () => reader.close();
  }, [reader, sourceKind, sourceAccountId, sourceTargetId]);
  useEffect(() => {
    const target = dialog.current;
    const focused = document.activeElement;
    if (target && !target.open) target.showModal();
    return () => {
      if (target?.open) target.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);
  const article = view.status === "ready" ? view.article : null;
  const cardTitle = fallbackTitle?.trim() || t("articleReader.label");
  const title = article?.title.trim() || cardTitle;
  const original = webAddress(article?.url ?? fallbackUrl ?? "");
  return createPortal(
    <dialog
      ref={dialog}
      className="contact-request-dialog article-dialog"
      aria-label={title}
      aria-busy={view.status === "loading"}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      // A browser may close the dialog even after a prevented cancel; keep React in step.
      onClose={close}
      // The dialog is a portal inside the conversation's scroller: scrolling and keys here
      // must not page or scroll the conversation behind it.
      onWheel={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
      onPointerDown={(event) => {
        event.stopPropagation();
        backdropDown.current = event.target === event.currentTarget;
      }}
      onClick={(event) => {
        if (backdropDown.current && event.target === event.currentTarget) close();
        backdropDown.current = false;
      }}
      onTouchStart={(event) => event.stopPropagation()}
      onTouchMove={(event) => event.stopPropagation()}
      onTouchEnd={(event) => event.stopPropagation()}
    >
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
              <a className="article-original" href={original} target="_blank" rel="noopener noreferrer">
                {t("articleReader.openOriginal")}
                <ArrowUpRight aria-hidden="true" size={14} />
              </a>
            </>
          ) : undefined
        }
        onClose={close}
        closeLabel={t("contactsUi.close")}
      />
      {article ? (
        <ArticleContent article={article} title={title} />
      ) : view.status === "failed" ? (
        <div className="article-status" role="alert">
          <Icon name="alert" />
          <strong>{emojiText(cardTitle)}</strong>
          <p>{problemText(view.problem)}</p>
          {canRetry(view.problem) && (
            <button type="button" className="secondary" onClick={() => reader.retry()}>
              {t("articleReader.tryAgain")}
            </button>
          )}
        </div>
      ) : (
        <div className="article-status" role="status">
          <Spinner size="md" />
          <strong>{emojiText(cardTitle)}</strong>
          <p>{t("articleReader.loading")}</p>
        </div>
      )}
    </dialog>,
    document.body,
  );
}

function ArticleContent({ article, title }: { article: MessageArticle; title: string }) {
  const published = publishedOn(article.publishedAt);
  const accountName = article.accountName?.trim() || "";
  const author = article.author?.trim() || "";
  const byline = [accountName, author && author !== accountName ? author : ""].filter(Boolean);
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
        <ArticleMarkdown markdown={article.markdown} />
      </article>
    </div>
  );
}
