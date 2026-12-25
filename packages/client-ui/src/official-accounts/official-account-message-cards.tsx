import { useState } from "react";
import { ArrowUpRight, Bell, BookOpen, Newspaper } from "lucide-react";
import type { MessageSummary, OfficialAccountArticleItem } from "@agent-wechat/shared";
import { webAddress } from "../article-markdown.ts";
import { ArticleReaderDialog } from "../article-reader.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";

type ArticlesSummary = Extract<MessageSummary, { kind: "official_account_articles" }>;
type TemplateSummary = Extract<MessageSummary, { kind: "template_notification" }>;

/**
 * Renders a single- or multi-article Official Account push inside a chat bubble.
 * Every readable `mp.weixin.qq.com` article opens the built-in ArticleReaderDialog
 * at its exact zero-based item index; other valid links open externally.
 */
export function OfficialAccountArticlesCard({
  summary,
  connection,
  account,
  messageId,
}: {
  summary: ArticlesSummary;
  connection?: Connection;
  account?: string;
  messageId?: string;
}) {
  const [readingItem, setReadingItem] = useState<OfficialAccountArticleItem | null>(null);
  const canRead = Boolean(connection && account && messageId);
  const items = summary.items;
  const sourceName = summary.accountName?.trim() || t("messageSummary.officialAccountArticles");

  return (
    <>
      <div className="bubble summary-card summary-oa-articles">
        <div className="summary-oa-list">
          {items.map((item, position) => {
            const title = item.title.trim() || item.digest?.trim() || t("officialAccounts.articlePosition", { index: item.index + 1 });
            const href = item.url ? webAddress(item.url) : null;
            const readable = canRead && item.articleReadable;
            const isCover = position === 0;
            return (
              <div key={item.index} className={`summary-oa-item${isCover ? " is-cover" : ""}`}>
                <div className="summary-oa-copy">
                  <strong className="summary-oa-title">{emojiText(title)}</strong>
                  {isCover && item.digest?.trim() && item.digest.trim() !== title && <span className="summary-card-sub">{emojiText(item.digest.trim())}</span>}
                </div>
                <div className="summary-oa-actions">
                  {readable ? (
                    <button
                      type="button"
                      className="summary-oa-read-btn"
                      aria-haspopup="dialog"
                      aria-label={t("officialAccounts.readArticleTitle", { title })}
                      onClick={() => setReadingItem(item)}
                    >
                      <BookOpen size={13} aria-hidden="true" />
                      <span>{t("officialAccounts.readArticle")}</span>
                    </button>
                  ) : href ? (
                    <a
                      className="summary-oa-link-btn"
                      href={href}
                      target="_blank"
                      rel="noopener noreferrer"
                      aria-label={t("sharedLink.open", { title, host: new URL(href).hostname })}
                    >
                      <span>{t("messageSummary.openLink")}</span>
                      <ArrowUpRight size={13} aria-hidden="true" />
                    </a>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
        <div className="summary-card-foot">
          <span className="summary-card-head">
            <Newspaper size={12} aria-hidden="true" />
            <span>{emojiText(sourceName)}</span>
          </span>
          <span className="summary-badge">{t("messageSummary.articleCount", { count: items.length })}</span>
        </div>
      </div>
      {readingItem && connection && account && messageId && (
        <ArticleReaderDialog
          source={{ kind: "message", accountId: account, messageId, itemIndex: readingItem.index }}
          fallbackTitle={readingItem.title}
          fallbackSource={summary.accountName}
          fallbackUrl={readingItem.url}
          connection={connection}
          close={() => setReadingItem(null)}
        />
      )}
    </>
  );
}

/** Renders an Official Account or Service Notification template card (`<template_detail>`). */
export function TemplateNotificationCard({ summary }: { summary: TemplateSummary }) {
  const title = summary.title?.trim() || summary.accountName?.trim() || t("messageSummary.templateNotification");
  const subtitle = summary.subtitle?.trim();
  const fields = summary.fields ?? [];
  const keyedFields = (() => {
    const seen = new Map<string, number>();
    return fields.map((field) => {
      const base = `${field.label}\0${field.value}`;
      const count = (seen.get(base) ?? 0) + 1;
      seen.set(base, count);
      return { key: `${base}\0${count}`, field };
    });
  })();
  const href = summary.url ? webAddress(summary.url) : null;

  return (
    <div className="bubble summary-card summary-template">
      <div className="summary-card-stack">
        {summary.accountName?.trim() && summary.accountName.trim() !== title && (
          <div className="summary-card-head">
            <Bell size={12} aria-hidden="true" />
            <span>{emojiText(summary.accountName.trim())}</span>
          </div>
        )}
        <span className="summary-card-title">{emojiText(title)}</span>
        {subtitle && subtitle !== title && <span className="summary-card-sub">{emojiText(subtitle)}</span>}
        {keyedFields.length > 0 && (
          <dl className="summary-template-fields">
            {keyedFields.map(({ key, field }) => (
              <div key={key} className="summary-template-row">
                {field.label.trim() && <dt>{emojiText(field.label.trim())}</dt>}
                <dd>{emojiText(field.value)}</dd>
              </div>
            ))}
          </dl>
        )}
      </div>
      <div className="summary-card-foot">
        <span>{t("messageSummary.templateNotification")}</span>
        {href && (
          <a className="summary-template-link" href={href} target="_blank" rel="noopener noreferrer">
            <span>{t("messageSummary.openLink")}</span>
            <ArrowUpRight size={12} aria-hidden="true" />
          </a>
        )}
      </div>
    </div>
  );
}
