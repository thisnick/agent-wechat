import type { RefObject } from "react";
import { createPortal } from "react-dom";
import type { NativeThread } from "@agent-wechat/shared";
import { formatLocale, t } from "./i18n.ts";
import type { FoldState, ThreadFolding } from "./thread-folding.ts";
import type { PreferenceState, ThreadMuting, ThreadPinning } from "./thread-pinning.ts";
import { threadBadgeCount, threadPreview } from "./thread-preview.ts";
import type { ThreadUnread, ThreadUnreadState } from "./thread-unread.ts";
import { Icon } from "./ui.tsx";

export function ThreadInfoCard({
  card,
  infoId,
  name,
  accountName,
  thread,
  lastActivity,
  onEnter,
  onLeave,
}: {
  card: RefObject<HTMLDivElement | null>;
  infoId: string;
  name: string;
  accountName: string | undefined;
  thread: NativeThread;
  lastActivity: Date | null;
  onEnter: () => void;
  onLeave: () => void;
}) {
  const unread = threadBadgeCount(thread);
  return createPortal(
    <div ref={card} id={infoId} role="tooltip" className="thread-info-card" onPointerEnter={onEnter} onPointerLeave={onLeave}>
      <div className="thread-info-heading">
        <strong>{name}</strong>
        {lastActivity && (
          <time dateTime={lastActivity.toISOString()}>
            {lastActivity.toLocaleString(formatLocale(), {
              month: "short",
              day: "numeric",
              hour: "numeric",
              minute: "2-digit",
            })}
          </time>
        )}
      </div>
      <div className="thread-info-meta">
        <Icon name={thread.kind === "group" ? "people" : "chat"} />
        <span>{[accountName, thread.kind === "group" ? t("conversationRow.groupChat") : t("conversationRow.directChat")].filter(Boolean).join(" · ")}</span>
      </div>
      {(unread > 0 || thread.muted === true || thread.folded === true) && (
        <div className="thread-info-meta">
          {[
            unread > 0 ? t("conversationRow.unread", { unreadCount: unread }) : "",
            thread.muted === true ? t("conversationRow.notificationsMuted") : "",
            thread.folded === true ? t("threadFold.minimizedBadge") : "",
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
      )}
      <p>{threadPreview(thread)}</p>
    </div>,
    document.body,
  );
}

export function ThreadRowMenu({
  menu,
  menuId,
  name,
  anchor,
  contextPoint,
  isGroup,
  unread,
  unreadModel,
  pin,
  pinModel,
  pinLabel,
  mute,
  muteModel,
  muteLabel,
  fold,
  foldModel,
  close,
}: {
  menu: RefObject<HTMLDivElement | null>;
  menuId: string;
  name: string;
  anchor: DOMRect | undefined;
  contextPoint?: { x: number; y: number } | null;
  isGroup: boolean;
  unread: ThreadUnreadState;
  unreadModel: ThreadUnread;
  pin: PreferenceState<"pinned">;
  pinModel: ThreadPinning;
  pinLabel: string;
  mute: PreferenceState<"muted">;
  muteModel: ThreadMuting;
  muteLabel: string;
  fold: FoldState;
  foldModel: ThreadFolding;
  close: (restore?: boolean) => void;
}) {
  const showUnreadItem = unread.unread ? unread.canMarkRead : unread.supported;
  const unreadLabel = unread.unread ? t("conversationRow.markAsRead") : t("conversationRow.markAsUnread");
  const foldLabel = fold.folded ? t("threadFold.moveOutOfMinimized") : isGroup ? t("threadFold.minimizeGroup") : t("threadFold.minimizeChat");
  const foldTitle = fold.muteRequired
    ? isGroup
      ? t("threadFold.muteGroupFirstToMinimize")
      : t("threadFold.muteChatFirstToMinimize")
    : fold.folded === null
      ? t("threadFold.stateUnavailable")
      : undefined;

  const baseTop = contextPoint ? contextPoint.y + 2 : (anchor?.bottom ?? 8) + 4;
  const baseLeft = contextPoint ? contextPoint.x : (anchor?.right ?? 8) - 188;

  return createPortal(
    <div
      ref={menu}
      id={menuId}
      role="menu"
      tabIndex={-1}
      aria-label={t("conversationRow.actions", { name })}
      className="thread-row-menu"
      style={{
        top: Math.max(8, Math.min(baseTop, innerHeight - 250)),
        left: Math.max(8, Math.min(baseLeft, innerWidth - 204)),
      }}
      onKeyDown={(event) => {
        const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')];
        const index = items.indexOf(document.activeElement as HTMLButtonElement);
        if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
          event.preventDefault();
          const next =
            event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
          items[next]?.focus();
        } else if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          close(true);
        } else if (event.key === "Tab") close(true);
        else if (event.key.length === 1 && event.key.trim() && !event.ctrlKey && !event.altKey && !event.metaKey) {
          const next = [...items.slice(index + 1), ...items.slice(0, index + 1)].find((item) =>
            item.textContent?.trim().toLowerCase().startsWith(event.key.toLowerCase()),
          );
          if (next) {
            event.preventDefault();
            next.focus();
          }
        }
      }}
    >
      {showUnreadItem && (
        <>
          <button
            type="button"
            role="menuitem"
            className="is-featured"
            disabled={unread.disabled}
            title={unread.permissionDenied ? t("conversationRow.readStatePermission") : undefined}
            onClick={() => {
              close(true);
              void unreadModel.toggle();
            }}
          >
            <Icon name={unread.unread ? "mail-open" : "mail"} />
            {unreadLabel}
          </button>
          <hr className="menu-divider" />
        </>
      )}
      {fold.supported && (
        <button
          type="button"
          role="menuitem"
          disabled={fold.disabled}
          title={foldTitle}
          onClick={() => {
            close(true);
            void foldModel.toggle();
          }}
        >
          <Icon name={fold.folded ? "folder-output" : "folder"} />
          {foldLabel}
        </button>
      )}
      <button
        type="button"
        role="menuitem"
        disabled={pin.disabled}
        title={!pin.supported ? t("conversationRow.pinningIsnTSupportedChat") : pin.pinned === null ? t("conversationRow.pinStateUnavailable") : undefined}
        onClick={() => {
          close(true);
          void pinModel.toggle();
        }}
      >
        <Icon name="pin" />
        {pinLabel}
      </button>
      <button
        type="button"
        role="menuitem"
        disabled={mute.disabled}
        onClick={() => {
          close(true);
          void muteModel.toggle();
        }}
      >
        <Icon name={mute.muted ? "bell" : "bell-off"} />
        {muteLabel}
      </button>
      {fold.supported && (fold.uncertain || fold.error || fold.folded === null) && (
        <button
          type="button"
          role="menuitem"
          disabled={fold.busy}
          onClick={() => {
            close(true);
            void foldModel.check();
          }}
        >
          <Icon name="refresh" />
          {fold.uncertain ? t("threadFold.checkStatus") : t("threadFold.refreshState")}
        </button>
      )}
      {(mute.uncertain || mute.error || mute.muted === null) && (
        <button
          type="button"
          role="menuitem"
          disabled={mute.busy}
          onClick={() => {
            close(true);
            void muteModel.check();
          }}
        >
          <Icon name="refresh" />
          {mute.uncertain ? t("conversationRow.checkNotificationStatus") : t("conversationRow.refreshNotificationState")}
        </button>
      )}
      {(pin.uncertain || pin.error) && (
        <button
          type="button"
          role="menuitem"
          disabled={pin.busy}
          onClick={() => {
            close(true);
            void pinModel.check();
          }}
        >
          <Icon name="refresh" />
          {pin.uncertain ? t("conversationRow.checkStatus") : t("conversationRow.refresh")}
        </button>
      )}
      {pin.pinned === null && !pin.error && !pin.uncertain && (
        <button
          type="button"
          role="menuitem"
          disabled={pin.busy}
          onClick={() => {
            close(true);
            void pinModel.check();
          }}
        >
          <Icon name="refresh" />
          {t("conversationRow.refreshPinState")}
        </button>
      )}
    </div>,
    document.body,
  );
}
