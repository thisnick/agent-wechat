import { createElement, type ReactNode, useMemo, useState } from "react";
import { type Block, type Inline, parseArticleMarkdown } from "./article-markdown.ts";
import { t } from "./i18n.ts";
import { Icon } from "./ui.tsx";

/**
 * An article body drawn from the daemon's Markdown. Every element here is built from the
 * parsed tree: nothing from the article is inserted as HTML.
 */
export function ArticleMarkdown({ markdown }: { markdown: string }) {
  const blocks = useMemo(() => parseArticleMarkdown(markdown), [markdown]);
  return el("div", { className: "article-body" }, blocks.map(block));
}

/**
 * An element with its children passed one by one. The tree never changes after it is
 * parsed, so its nodes need no keys.
 */
function el(tag: string, props: Record<string, unknown> | null, children: ReactNode[]): ReactNode {
  return createElement(tag, props, ...children);
}

/** The dialog's own headings take the first levels, so the article's start below them. */
const HEADINGS = ["h4", "h4", "h5", "h6", "h6", "h6"];

function block(node: Block): ReactNode {
  switch (node.kind) {
    case "heading":
      return el(HEADINGS[node.level - 1] ?? "h6", { className: `article-heading level-${node.level}` }, node.children.map(inline));
    case "paragraph":
      return el("p", null, node.children.map(inline));
    case "rule":
      return <hr />;
    case "code":
      return (
        <pre>
          <code>{node.text}</code>
        </pre>
      );
    case "quote":
      return el("blockquote", null, node.children.map(block));
    case "list":
      return el(
        node.ordered ? "ol" : "ul",
        null,
        node.items.map((item) => el("li", null, item.map(block))),
      );
    case "table": {
      const row = (tag: string, props: Record<string, unknown> | null, cells: Inline[][]) =>
        el(
          "tr",
          null,
          cells.map((cell) => el(tag, props, cell.map(inline))),
        );
      return (
        <div className="article-table">
          <table>
            <thead>{row("th", { scope: "col" }, node.head)}</thead>
            {el(
              "tbody",
              null,
              node.rows.map((cells) => row("td", null, cells)),
            )}
          </table>
        </div>
      );
    }
  }
}

function inline(node: Inline): ReactNode {
  switch (node.kind) {
    case "text":
      return node.text;
    case "break":
      return <br />;
    case "code":
      return <code>{node.text}</code>;
    case "strong":
      return el("strong", null, node.children.map(inline));
    case "emphasis":
      return el("em", null, node.children.map(inline));
    case "link":
      return el("a", { href: node.href, target: "_blank", rel: "noopener noreferrer", referrerPolicy: "no-referrer" }, node.children.map(inline));
    case "image":
      return <ArticleImage src={node.src} alt={node.alt} />;
  }
}

/**
 * A picture the article names by address, loaded by the browser without a referrer. One
 * that does not load leaves a link to it in its place.
 */
function ArticleImage({ src, alt }: { src: string; alt: string }) {
  const [failed, setFailed] = useState(false);
  if (failed)
    return (
      <a className="article-image-missing" href={src} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
        <Icon name="image-off" />
        <span>{alt || t("articleReader.imageNotShown")}</span>
        <span className="article-image-open">{t("articleReader.openImage")}</span>
      </a>
    );
  return <img className="article-image" src={src} alt={alt} loading="lazy" decoding="async" referrerPolicy="no-referrer" onError={() => setFailed(true)} />;
}
