import { useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import type { NativeThread } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { ConversationAvatar } from "./avatars.tsx";
import { ThreadInfoCard, ThreadRowMenu } from "./conversation-row-overlays.tsx";
import { t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { FoldFeedback } from "./thread-folding.tsx";
import { PinFeedback } from "./thread-pinning.tsx";
import { threadBadgeCount, threadPreview } from "./thread-preview.ts";
import { UnreadFeedback } from "./thread-unread.tsx";
import { Icon } from "./ui.tsx";
import { useDismissableLayer } from "./use-dismissable-layer.ts";

export function ConversationRow({
  connection,
  account,
  thread,
  name,
  selected,
  select,
  heading,
  divider,
  liveCall,
}: {
  connection: Connection;
  account: string;
  thread: NativeThread;
  name: string;
  selected: boolean;
  select: () => void;
  heading?: boolean;
  divider?: boolean;
  liveCall?: "active" | "invitation";
}) {
  const model = connection.threadPinning(account, thread.id);
  const pin = useSyncExternalStore(model.subscribe, model.snapshot);
  const muteModel = connection.threadMuting(account, thread.id);
  const mute = useSyncExternalStore(muteModel.subscribe, muteModel.snapshot);
  const foldModel = connection.threadFolding(account, thread.id);
  const fold = useSyncExternalStore(foldModel.subscribe, foldModel.snapshot);
  const unreadModel = connection.threadUnread(account, thread.id);
  const unreadState = useSyncExternalStore(unreadModel.subscribe, unreadModel.snapshot);
  const [open, setOpen] = useState(false);
  const [contextPoint, setContextPoint] = useState<{ x: number; y: number } | null>(null);
  const [info, setInfo] = useState(false);
  const frame = useRef<HTMLDivElement>(null);
  const moreTrigger = useRef<HTMLButtonElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const infoTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const infoId = useId();
  const hideInfo = () => {
    clearTimeout(infoTimer.current);
    setInfo(false);
  };
  const showInfo = () => {
    clearTimeout(infoTimer.current);
    if (!open) infoTimer.current = setTimeout(() => setInfo(true), 450);
  };
  const leaveInfo = () => {
    clearTimeout(infoTimer.current);
    infoTimer.current = setTimeout(() => setInfo(false), 150);
  };
  useEffect(() => () => clearTimeout(infoTimer.current), []);
  useLayoutEffect(() => {
    if (!info || !frame.current || !card.current) return;
    const row = frame.current.getBoundingClientRect();
    const { width, height } = card.current.getBoundingClientRect();
    const right = row.right + 8;
    card.current.style.left = `${Math.max(8, Math.min(right + width <= innerWidth - 8 ? right : row.left - width - 8, innerWidth - width - 8))}px`;
    card.current.style.top = `${Math.max(8, Math.min(row.top, innerHeight - height - 8))}px`;
  }, [info, thread]);
  const menuId = useId();
  const unread = threadBadgeCount(thread);
  const focused = frame.current?.contains(document.activeElement) ? (document.activeElement as HTMLElement) : null;
  useLayoutEffect(() => {
    if (focused?.isConnected && document.activeElement === document.body) focused.focus({ preventScroll: true });
  });
  const close = (restore = false) => {
    setOpen(false);
    setContextPoint(null);
    if (restore) {
      const target =
        moreTrigger.current && !moreTrigger.current.disabled
          ? moreTrigger.current
          : trigger.current && !trigger.current.disabled
            ? trigger.current
            : frame.current?.querySelector<HTMLButtonElement>(".chat-row");
      target?.focus({ preventScroll: true });
    }
  };
  useDismissableLayer(open, {
    isInside: (target) => Boolean(menu.current?.contains(target) || moreTrigger.current?.contains(target) || trigger.current?.contains(target)),
    onDismiss: () => close(false),
    onEscapeDismiss: () => close(true),
  });
  useLayoutEffect(() => {
    if (!open) return;
    const items = menu.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)');
    (items?.[0] ?? menu.current)?.focus();
    const scrolled = (event: Event) => {
      const target = event.target;
      if (event.type === "resize" || target === document || (target instanceof Element && frame.current && target.contains(frame.current))) close(true);
    };
    window.addEventListener("resize", scrolled);
    document.addEventListener("scroll", scrolled, true);
    return () => {
      window.removeEventListener("resize", scrolled);
      document.removeEventListener("scroll", scrolled, true);
    };
  }, [open]);
  useEffect(() => {
    if (!info) return;
    const dismiss = (event: Event) => {
      const target = event.target;
      if (
        event.type === "resize" ||
        event.type === "pointerdown" ||
        event.type === "fullscreenchange" ||
        event.type === "popstate" ||
        target === document ||
        (target instanceof Element && frame.current && target.contains(frame.current))
      )
        hideInfo();
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") hideInfo();
    };
    document.addEventListener("pointerdown", dismiss, true);
    document.addEventListener("keydown", escape);
    document.addEventListener("fullscreenchange", dismiss);
    window.addEventListener("popstate", dismiss);
    document.addEventListener("scroll", dismiss, true);
    window.addEventListener("resize", dismiss);
    return () => {
      document.removeEventListener("pointerdown", dismiss, true);
      document.removeEventListener("keydown", escape);
      document.removeEventListener("fullscreenchange", dismiss);
      window.removeEventListener("popstate", dismiss);
      document.removeEventListener("scroll", dismiss, true);
      window.removeEventListener("resize", dismiss);
    };
  }, [info]);
  const anchor = (moreTrigger.current ?? trigger.current)?.getBoundingClientRect();
  const displayedPin = pin.preview ?? pin.pinned;
  const label = displayedPin ? t("conversationRow.unpinChat") : t("conversationRow.pinChat");
  const muteLabel = mute.muted ? t("conversationRow.unmuteNotifications") : t("conversationRow.muteNotifications");
  const showUnfoldAction = thread.folded === true && fold.supported;
  const accountName = connection.session.snapshot().accounts.find((item) => item.id === account)?.alias;
  const value = thread.lastMessage?.createdAt;
  const date = value ? new Date(/^\d+$/.test(value) ? Number(value) * 1000 : value) : null;
  const lastActivity = date && Number.isFinite(date.getTime()) ? date : null;
  return (
    <div className="thread-list-item" data-thread-id={thread.id}>
      {heading && <div className="pinned-heading">{t("conversationRow.pinned")}</div>}
      {divider && <div className="pinned-divider" aria-hidden="true" />}
      <div
        ref={frame}
        className={`chat-row-frame ${showUnfoldAction ? "has-four-actions" : "has-three-actions"}`}
        data-menu-open={open}
        onPointerEnter={(event) => {
          if (event.pointerType === "mouse") showInfo();
        }}
        onPointerLeave={leaveInfo}
        onFocus={showInfo}
        onBlur={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget)) hideInfo();
        }}
        onContextMenu={(event) => {
          event.preventDefault();
          hideInfo();
          setContextPoint({ x: event.clientX, y: event.clientY });
          setOpen(true);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape" && info) {
            event.preventDefault();
            hideInfo();
          }
          if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
            event.preventDefault();
            hideInfo();
            setContextPoint(null);
            setOpen(true);
          }
        }}
      >
        <button
          className={`chat-row ${selected ? "selected" : ""}`}
          onClick={select}
          aria-current={selected ? "true" : undefined}
          aria-describedby={info ? infoId : undefined}
        >
          <ConversationAvatar connection={connection} account={account} username={thread.id} name={name} members={thread.avatarMembers} />
          <div className="chat-copy">
            <div className="chat-top">
              <span className="chat-name">{name}</span>
              {liveCall && (
                <span className="thread-call-pill">
                  <span className="call-live-dot" aria-hidden="true" />
                  {liveCall === "active" ? t("calls.liveBadge") : t("calls.joinBadge")}
                </span>
              )}
            </div>
            <div className="preview-row">
              <span className="preview">{threadPreview(thread)}</span>
              {unread > 0 && <span className="count">{unread}</span>}
            </div>
          </div>
        </button>
        <span
          className="thread-row-status"
          aria-label={
            [thread.pinned === true ? t("conversationRow.pinned2") : "", thread.muted === true ? t("conversationRow.notificationsMuted") : ""]
              .filter(Boolean)
              .join(", ") || undefined
          }
        >
          {thread.pinned === true && (
            <span className="thread-pin-icon">
              <Icon name="pin" />
            </span>
          )}
          {thread.muted === true && <Icon name="bell-off" />}
        </span>
        <div className="thread-row-actions">
          <button
            ref={moreTrigger}
            type="button"
            className="thread-row-more icon-btn"
            aria-label={t("conversationRow.actions", { name })}
            title={t("conversationRow.moreActions")}
            aria-haspopup="menu"
            aria-expanded={open}
            aria-controls={open ? menuId : undefined}
            onClick={(event) => {
              event.stopPropagation();
              hideInfo();
              setContextPoint(null);
              setOpen((was) => !was);
            }}
          >
            {unreadState.busy ? <Spinner size="xs" className="pin-spinner" /> : <Icon name="more" />}
          </button>
          {showUnfoldAction && (
            <button
              type="button"
              className="thread-row-unfold icon-btn"
              aria-label={fold.saving ? t("threadFold.removingFromMinimized") : t("threadFold.moveOutOfMinimized")}
              title={t("threadFold.moveOutOfMinimized")}
              disabled={fold.disabled}
              aria-disabled={fold.disabled}
              onClick={() => {
                hideInfo();
                void foldModel.toggle();
              }}
            >
              {fold.saving ? <Spinner size="xs" className="pin-spinner" /> : <Icon name="folder-output" />}
            </button>
          )}
          <button
            ref={trigger}
            className="thread-row-pin icon-btn"
            aria-label={pin.saving ? t("conversationRow.savingPin") : pin.pinned === null ? t("conversationRow.pinStateUnavailable") : label}
            aria-pressed={displayedPin ?? undefined}
            title={!pin.supported ? t("conversationRow.pinningIsnTSupportedChat") : pin.pinned === null ? t("conversationRow.pinStateUnavailable") : label}
            disabled={!pin.supported || pin.pinned === null}
            aria-disabled={pin.disabled}
            onClick={() => {
              hideInfo();
              void model.toggle();
            }}
          >
            {pin.saving ? <Spinner size="xs" className="pin-spinner" /> : <Icon name={displayedPin ? "unpin" : "pin"} />}
          </button>
          <button
            className="thread-row-mute icon-btn"
            aria-label={
              mute.saving ? t("conversationRow.savingNotifications") : mute.muted === null ? t("conversationRow.notificationStateUnavailable") : muteLabel
            }
            aria-pressed={mute.muted ?? undefined}
            title={
              !mute.supported
                ? t("conversationRow.notificationsArenTSupportedChat")
                : mute.muted === null
                  ? t("conversationRow.notificationStateUnavailable")
                  : muteLabel
            }
            disabled={!mute.supported || mute.muted === null}
            aria-disabled={mute.disabled}
            onClick={() => {
              hideInfo();
              void muteModel.toggle();
            }}
          >
            {mute.saving ? <Spinner size="xs" className="pin-spinner" /> : <Icon name={mute.muted ? "bell" : "bell-off"} />}
          </button>
        </div>
      </div>
      <PinFeedback model={model} />
      <PinFeedback model={muteModel} kind="notification" />
      <FoldFeedback model={foldModel} />
      <UnreadFeedback model={unreadModel} />
      {info && !open && (
        <ThreadInfoCard
          card={card}
          infoId={infoId}
          name={name}
          accountName={accountName}
          thread={thread}
          lastActivity={lastActivity}
          onEnter={() => clearTimeout(infoTimer.current)}
          onLeave={leaveInfo}
        />
      )}
      {open && (
        <ThreadRowMenu
          menu={menu}
          menuId={menuId}
          name={name}
          anchor={anchor}
          contextPoint={contextPoint}
          isGroup={thread.id.endsWith("@chatroom")}
          unread={unreadState}
          unreadModel={unreadModel}
          pin={pin}
          pinModel={model}
          pinLabel={label}
          mute={mute}
          muteModel={muteModel}
          muteLabel={muteLabel}
          fold={fold}
          foldModel={foldModel}
          close={close}
        />
      )}
    </div>
  );
}
