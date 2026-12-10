import { createElement, useMemo, type ReactNode } from "react";
import { Loader2, RotateCw } from "lucide-react";
import type { Favorite, FavoriteDataItem } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { FavoriteDataItemView } from "./favorite-media-views.tsx";
import { parseFavoriteNoteHtml, type SafeNoteNode } from "./favorite-note-html.ts";
import { findNoteHtmlBodyItem, noteBodyText, noteVisibleAttachments } from "./favorites-helpers.ts";
import { useFavoriteNoteHtml } from "./use-favorite-media.ts";

function containsAttachmentNode(nodes: readonly SafeNoteNode[]): boolean {
  for (const node of nodes) {
    if (node.kind === "attachment") return true;
    if (node.kind === "element" && containsAttachmentNode(node.children)) return true;
  }
  return false;
}

function renderSafeNoteNodes(
  nodes: readonly SafeNoteNode[],
  prefix: string,
  renderAttachment: (htmlId: string, dataId: string | null, key: string) => ReactNode,
): ReactNode[] {
  return nodes.map((node, index) => {
    const key = `${prefix}-${index}`;
    if (node.kind === "text") return node.text;
    if (node.kind === "break") return <br key={key} />;
    if (node.kind === "hr") return <hr key={key} />;
    if (node.kind === "attachment") return renderAttachment(node.htmlId, node.dataId, key);

    const children = renderSafeNoteNodes(node.children, key, renderAttachment);
    if (node.tag === "a" && node.href) {
      return (
        <a key={key} href={node.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
          {children}
        </a>
      );
    }
    const elementTag = node.tag === "p" && containsAttachmentNode(node.children) ? "div" : node.tag;
    return createElement(elementTag, { key }, ...children);
  });
}

function attachmentKeyList(items: readonly FavoriteDataItem[]): { key: string; item: FavoriteDataItem }[] {
  const counts = new Map<string, number>();
  return items.map((item) => {
    const base = item.dataId ?? `${item.type}:${item.title ?? ""}:${item.format ?? ""}:${item.size ?? ""}:${item.description ?? ""}`;
    const seen = (counts.get(base) ?? 0) + 1;
    counts.set(base, seen);
    return { key: `${base}#${seen}`, item };
  });
}

/**
 * Renders a Favorites note body from its sanitized `WeNoteHtmlFile` HTML (with interactive
 * inline photo, video, and file placeholders), falling back cleanly to `noteBodyText` plus
 * attachment cards while loading or when HTML is unavailable.
 */
export function FavoriteNoteBody({
  connection,
  account,
  favorite,
  onOpenPhoto,
}: {
  connection: Connection;
  account: string;
  favorite: Favorite;
  onOpenPhoto: (dataId: string) => void;
}) {
  const bodyItem = findNoteHtmlBodyItem(favorite);
  const noteHtml = useFavoriteNoteHtml(connection.favoriteMedia, account, favorite.id, bodyItem?.dataId);
  const fallbackText = noteBodyText(favorite);
  const allAttachments = useMemo(() => noteVisibleAttachments(favorite), [favorite]);

  const parsed = useMemo(() => {
    if (!noteHtml.html) return null;
    const result = parseFavoriteNoteHtml(noteHtml.html, favorite.dataItems);
    return result.hasVisibleContent ? result : null;
  }, [noteHtml.html, favorite.dataItems]);

  const attachmentByHtmlId = useMemo(() => {
    const map = new Map<string, FavoriteDataItem>();
    for (const item of allAttachments) {
      if (item.htmlId && !map.has(item.htmlId)) map.set(item.htmlId, item);
    }
    return map;
  }, [allAttachments]);

  const attachmentByDataId = useMemo(() => {
    const map = new Map<string, FavoriteDataItem>();
    for (const item of allAttachments) {
      if (item.dataId && !map.has(item.dataId)) map.set(item.dataId, item);
    }
    return map;
  }, [allAttachments]);

  if (parsed) {
    const trailing = attachmentKeyList(parsed.trailingAttachments);
    return (
      <div className="fav-prose-section">
        <div className="fav-prose fav-note-rich">
          {renderSafeNoteNodes(parsed.nodes, "note", (htmlId, dataId, key) => {
            const matched = attachmentByHtmlId.get(htmlId) ?? (dataId ? attachmentByDataId.get(dataId) : undefined);
            if (!matched) return null;
            return (
              <div key={key} className="fav-note-inline-attachment">
                <FavoriteDataItemView connection={connection} account={account} favoriteId={favorite.id} item={matched} onOpenPhoto={onOpenPhoto} />
              </div>
            );
          })}
        </div>
        {trailing.length > 0 && (
          <div className="fav-attachments">
            {trailing.map(({ key, item }) => (
              <FavoriteDataItemView key={key} connection={connection} account={account} favoriteId={favorite.id} item={item} onOpenPhoto={onOpenPhoto} />
            ))}
          </div>
        )}
      </div>
    );
  }

  const rows = attachmentKeyList(allAttachments);
  return (
    <div className="fav-prose-section">
      {noteHtml.loading && !fallbackText && (
        <div className="fav-note-loading" role="status">
          <Loader2 size={14} className="fav-spin" aria-hidden="true" />
          <span>{t("favorites.loadingNoteBody")}</span>
        </div>
      )}
      {fallbackText && <div className="fav-prose">{fallbackText}</div>}
      {!fallbackText && rows.length === 0 && !noteHtml.loading && noteHtml.error && (
        <div className="fav-note-error" role="status">
          <span>{noteHtml.error.message}</span>
          {noteHtml.error.retryable && (
            <button type="button" className="fav-subtle-btn" onClick={noteHtml.retry}>
              <RotateCw size={12} aria-hidden="true" />
              <span>{t("favorites.retry")}</span>
            </button>
          )}
        </div>
      )}
      {rows.length > 0 && (
        <div className="fav-attachments">
          {rows.map(({ key, item }) => (
            <FavoriteDataItemView key={key} connection={connection} account={account} favoriteId={favorite.id} item={item} onOpenPhoto={onOpenPhoto} />
          ))}
        </div>
      )}
    </div>
  );
}
