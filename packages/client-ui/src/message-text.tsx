import { Fragment, type MouseEvent, useMemo } from "react";
import { emojiTextPart } from "./emoji-text.ts";
import { splitMessageText } from "./message-text-links.ts";
import "./message-text.css";

function handleLinkClick(event: MouseEvent<HTMLAnchorElement>) {
  // Let clicks bubble to document-level desktop link handling (`installDesktopLinks`).
  // Suppress navigation only when the user dragged to select text inside or across the link.
  if (event.detail <= 0) return;
  const selection = typeof window !== "undefined" ? window.getSelection() : null;
  if (selection && !selection.isCollapsed && selection.containsNode?.(event.currentTarget, true)) {
    event.preventDefault();
  }
}

function handleLinkContextMenu(event: MouseEvent<HTMLAnchorElement>) {
  event.stopPropagation();
}

/**
 * Renders plain message text with inline clickable web addresses while preserving
 * exact visible text and display-only emoji alias rendering outside links.
 */
export function MessageText({ text, emoji = true }: { text: string; emoji?: boolean }) {
  const parts = useMemo(() => splitMessageText(text), [text]);
  if (parts.length === 0) return null;
  return (
    <>
      {parts.map((part) =>
        part.kind === "link" ? (
          <a
            key={part.start}
            className="message-inline-link"
            href={part.href}
            target="_blank"
            rel="noopener noreferrer"
            onClick={handleLinkClick}
            onContextMenu={handleLinkContextMenu}
          >
            {part.text}
          </a>
        ) : (
          <Fragment key={part.start}>{emoji ? emojiTextPart(part.text) : part.text}</Fragment>
        ),
      )}
    </>
  );
}
