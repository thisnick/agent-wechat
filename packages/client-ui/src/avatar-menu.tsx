import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { NativeMessage } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";
import "./pat.css";

/**
 * Right-click (or the context-menu key) on a message's avatar: "Pat" its
 * sender, as the official client's "Tickle", and open their contact card.
 * The clicked message is the pat's reference message.
 */
export function AvatarMenu({
  message,
  senderId,
  name,
  self,
  connection,
  disabled,
  onViewContact,
  children,
}: {
  message: NativeMessage;
  senderId: string;
  name: string;
  self: boolean;
  connection: Connection;
  /** No menu: the sender is unknown or the message was recalled. */
  disabled?: boolean;
  onViewContact?: () => void;
  children: ReactNode;
}) {
  const [point, setPoint] = useState<{ x: number; y: number } | null>(null);
  const [status, setStatus] = useState<{ text: string; x: number; y: number } | null>(null);
  const menu = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!point) return;
    menu.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
    const dismiss = (event: Event) => {
      if (event.type !== "pointerdown" || !menu.current?.contains(event.target as Node)) setPoint(null);
    };
    document.addEventListener("pointerdown", dismiss);
    window.addEventListener("resize", dismiss);
    document.addEventListener("scroll", dismiss, true);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      window.removeEventListener("resize", dismiss);
      document.removeEventListener("scroll", dismiss, true);
    };
  }, [point]);
  useEffect(() => {
    if (!status) return;
    const timer = setTimeout(() => setStatus(null), 4000);
    return () => clearTimeout(timer);
  }, [status]);
  const pat = async (at: { x: number; y: number }) => {
    setPoint(null);
    try {
      await connection.session.client.sendPat(
        message.accountId,
        { kind: "pat", threadId: message.threadId, userId: senderId, referenceMessageId: message.id },
        crypto.randomUUID(),
      );
    } catch (error) {
      setStatus({ text: t("pats.couldNotPat", { error: readableError(error) }), ...at });
    }
  };
  const anchor = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    const element = anchor.current;
    if (!element || disabled) return;
    // Listen on the wrapper so a click on the avatar keeps its own action.
    const contextMenu = (event: MouseEvent) => {
      event.preventDefault();
      setPoint({ x: event.clientX, y: event.clientY });
    };
    const keyDown = (event: KeyboardEvent) => {
      if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
      event.preventDefault();
      const box = (event.target as HTMLElement).getBoundingClientRect();
      setPoint({ x: box.right, y: box.bottom });
    };
    element.addEventListener("contextmenu", contextMenu);
    element.addEventListener("keydown", keyDown);
    return () => {
      element.removeEventListener("contextmenu", contextMenu);
      element.removeEventListener("keydown", keyDown);
    };
  }, [disabled]);
  if (disabled) return <>{children}</>;
  return (
    <span ref={anchor} className="avatar-menu-anchor">
      {children}
      {point &&
        createPortal(
          <div
            ref={menu}
            role="menu"
            tabIndex={-1}
            aria-label={t("pats.avatarActions", { name })}
            className="thread-row-menu avatar-menu"
            style={{ top: Math.max(8, Math.min(point.y, innerHeight - 100)), left: Math.max(8, Math.min(point.x, innerWidth - 188)) }}
            onKeyDown={(event) => {
              const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
              const index = items.indexOf(document.activeElement as HTMLButtonElement);
              if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                event.preventDefault();
                items[(index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
              } else if (event.key === "Escape" || event.key === "Tab") {
                event.preventDefault();
                setPoint(null);
              }
            }}
          >
            <button type="button" role="menuitem" onClick={() => void pat(point)}>
              {self ? t("pats.patYourself") : t("pats.patName", { name })}
            </button>
            {onViewContact && (
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setPoint(null);
                  onViewContact();
                }}
              >
                {t("pats.viewContactDetails")}
              </button>
            )}
          </div>,
          document.body,
        )}
      {status &&
        createPortal(
          <span className="avatar-menu-status" role="status" style={{ top: status.y, left: Math.max(8, Math.min(status.x, innerWidth - 268)) }}>
            {status.text}
          </span>,
          document.body,
        )}
    </span>
  );
}
