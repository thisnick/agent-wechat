import { isFavoritableMessage, isPinnableGroupMessage, WECHAT_MESSAGE_TYPE, type NativeMessage, type NativeThread } from "@agent-wechat/shared";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { AvatarMenu } from "./avatar-menu.tsx";
import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import { messageSenderCardTarget } from "./contact-card-helpers.ts";
import { useConversationNavigation } from "./conversation-navigation.tsx";
import { canDownloadMessage } from "./download-helpers.ts";
import { useForward } from "./forward-context.ts";
import { canForwardMessage } from "./forward-helpers.ts";
import { useGroupPins } from "./group-pins-context.tsx";
import { t } from "./i18n.ts";
import { ProgressiveImage } from "./media-frame.tsx";
import { collageLayout, MAX_COLLAGE_TILES } from "./media-groups.ts";
import { cachedVariant, canAutoRetrieve, canRetrieve, imagePreview, isVideoMessage, standardImage, videoAsset } from "./media-variants.ts";
import { useMediaViewer } from "./media-viewer-context.ts";
import { useAssetPreview } from "./media.tsx";
import { RecallConfirmation } from "./message-actions.tsx";
import { MessageMenu } from "./message-menu.tsx";
import { canRecall } from "./message-recall.ts";
import { messageDate as date, messageTime as time } from "./message-time.ts";
import { useMomentComposer } from "./moments/moment-composer-context.tsx";
import { prefillFromMessage } from "./moments/moment-composer-state.ts";
import { patTargetOf } from "./pats.ts";
import { PlayBadge } from "./primitives/play-badge.tsx";
import { isMediaReply } from "./quote-preview.ts";
import { QuotedReply } from "./quoted-reply.tsx";
import { useReply } from "./reply-context.ts";
import { canReply } from "./reply.ts";
import { readableError } from "./session.ts";
import { Button, Icon } from "./ui.tsx";
import { useDismissableLayer } from "./use-dismissable-layer.ts";
import { usePictureOnScreen, useVisible } from "./visible.tsx";
import "./media-collage.css";

type TileContextMenuState = {
  message: NativeMessage;
  x: number;
  y: number;
  trigger: HTMLElement | null;
};

type TileStatusState = {
  text: string;
  persistent?: boolean;
};

/** Borderless adaptive collage message representing a received or sent media set. */
export function MediaCollageMessage({
  messages,
  groupId,
  thread,
  connection,
  name,
  ownUsername,
  onOpenSenderCard,
}: {
  messages: NativeMessage[];
  groupId: string;
  thread?: NativeThread;
  connection: Connection;
  name: (id: string) => string;
  ownUsername?: string | null;
  onOpenSenderCard?: (senderId: string, groupId?: string) => void;
}) {
  const first = messages[0];
  const navigation = useConversationNavigation();
  const forward = useForward();
  const gallery = useMediaViewer();
  const article = useRef<HTMLElement>(null);
  const { element: collageRef, visible } = useVisible<HTMLElement>();
  const [tileMenu, setTileMenu] = useState<TileContextMenuState | null>(null);
  const tileMenuRef = useRef<TileContextMenuState | null>(null);
  tileMenuRef.current = tileMenu;
  const [recallTarget, setRecallTarget] = useState<NativeMessage | null>(null);
  const [tileStatus, setTileStatus] = useState<TileStatusState | null>(null);
  const favoriteBusyRef = useRef<Set<string>>(new Set());

  const showTileStatus = useCallback((text: string, persistent = false) => {
    setTileStatus({ text, persistent });
  }, []);

  const closeTileMenu = useCallback((restoreFocus = false) => {
    const trigger = restoreFocus ? tileMenuRef.current?.trigger : null;
    setTileMenu(null);
    trigger?.focus();
  }, []);

  useEffect(() => {
    if (!tileStatus || tileStatus.persistent) return;
    const timer = setTimeout(() => setTileStatus(null), 2500);
    return () => clearTimeout(timer);
  }, [tileStatus]);

  useEffect(() => {
    if (tileMenu && !messages.some((item) => item.id === tileMenu.message.id)) {
      setTileMenu(null);
    }
  }, [messages, tileMenu]);

  const own = first.direction === "outgoing";
  const trimmedSenderId = first.senderId?.trim() || "";
  const senderName = own ? t("main.you") : name(trimmedSenderId || first.threadId);
  const avatar = <HubAvatar connection={connection} account={first.accountId} username={trimmedSenderId || (!own ? first.threadId : null)} name={senderName} />;
  const senderCardTarget = onOpenSenderCard ? messageSenderCardTarget(first, ownUsername, thread) : null;
  const patTarget = patTargetOf(first, ownUsername);

  const targetId = navigation?.target?.id;
  const targetIndex = targetId ? messages.findIndex((item) => item.id === targetId) : -1;
  const visibleMessages = messages.slice(0, MAX_COLLAGE_TILES);
  const extraCount = Math.max(0, messages.length - visibleMessages.length);
  const layout = collageLayout(visibleMessages.length);
  const selecting = Boolean(forward?.selecting);
  const quotedMessage = messages.find(isMediaReply);
  const collage = (
    <section ref={collageRef} className="media-collage" aria-label={t("mediaCollage.mediaSetCount", { count: messages.length })}>
      <div className={`media-collage-grid layout-${layout}`}>
        {visibleMessages.map((item, idx) => {
          const isOverflowTile = idx === MAX_COLLAGE_TILES - 1 && extraCount > 0;
          const isTargetTile = targetIndex === idx || (isOverflowTile && targetIndex >= MAX_COLLAGE_TILES);
          const isSelected = Boolean(forward?.selectedIds.has(item.id));
          return (
            <MediaCollageTile
              key={item.id}
              message={item}
              index={idx}
              total={messages.length}
              connection={connection}
              visible={visible}
              extraCount={isOverflowTile ? extraCount : 0}
              isTarget={isTargetTile}
              selecting={selecting}
              selected={isSelected}
              onActivate={() => {
                if (selecting && forward) {
                  forward.toggleSelect(item);
                } else {
                  gallery?.open(item);
                }
              }}
              onContextMenu={(x, y, trigger) => {
                if (!selecting) setTileMenu({ message: item, x, y, trigger });
              }}
            />
          );
        })}
      </div>
    </section>
  );

  return (
    <article
      ref={article}
      className={`message media-collage-message ${own ? "own" : ""}${targetIndex >= 0 ? " quote-target" : ""}`}
      data-message-id={first.id}
      data-media-group-id={groupId}
      data-direction={first.direction}
    >
      {senderCardTarget ? (
        <button
          type="button"
          className="message-avatar-btn"
          aria-label={t("contactsUi.openContactCard", { name: senderName })}
          title={t("contactsUi.openContactCard", { name: senderName })}
          onClick={() => onOpenSenderCard?.(senderCardTarget.senderId, senderCardTarget.groupId)}
        >
          {avatar}
        </button>
      ) : (
        avatar
      )}
      <AvatarMenu
        message={first}
        senderId={patTarget}
        name={senderName}
        self={own}
        connection={connection}
        disabled={!patTarget}
        onViewContact={senderCardTarget && onOpenSenderCard ? () => onOpenSenderCard(senderCardTarget.senderId, senderCardTarget.groupId) : undefined}
        container={article}
      />
      <div className="message-body">
        {!own && (
          <div className="message-meta">
            <b>{name(trimmedSenderId || first.threadId)}</b>
          </div>
        )}
        <div className="message-line">
          <div className="message-content">
            <MediaCollageActions messages={messages} />
            {quotedMessage ? (
              <div className="media-reply">
                <QuotedReply message={quotedMessage} connection={connection} name={name} />
                {collage}
              </div>
            ) : (
              collage
            )}
            {tileStatus && (
              <small className="message-action-status" role="status">
                {tileStatus.text}
              </small>
            )}
          </div>
          <time className="message-time" dateTime={date(first.createdAt).toISOString()}>
            {time(first.createdAt)}
          </time>
        </div>
      </div>
      {tileMenu && (
        <MediaCollageTileMenu
          menuState={tileMenu}
          connection={connection}
          favoriteBusy={favoriteBusyRef}
          onClose={closeTileMenu}
          onRequestRecall={(target) => {
            setTileMenu(null);
            setRecallTarget(target);
          }}
          onStatus={showTileStatus}
        />
      )}
      {recallTarget && <TileRecallDialog message={recallTarget} connection={connection} onClose={() => setRecallTarget(null)} onStatus={showTileStatus} />}
    </article>
  );
}

function MediaCollageTile({
  message,
  index,
  total,
  connection,
  visible,
  extraCount,
  isTarget,
  selecting,
  selected,
  onActivate,
  onContextMenu,
}: {
  message: NativeMessage;
  index: number;
  total: number;
  connection: Connection;
  visible: boolean;
  extraCount: number;
  isTarget: boolean;
  selecting: boolean;
  selected: boolean;
  onActivate: () => void;
  onContextMenu: (x: number, y: number, trigger: HTMLElement) => void;
}) {
  const opening = useSyncExternalStore(connection.session.subscribe, connection.session.snapshot).opening;
  const model = connection.incomingMedia.get(message.accountId, message.id);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const outbox = connection.mediaOutbox(message.accountId);
  const sentFile = useSyncExternalStore(outbox.subscribe, () => outbox.sentPreview(message.id));

  const image = message.type === WECHAT_MESSAGE_TYPE.IMAGE;
  const video = isVideoMessage(message);
  const thumbAsset = state.assets.find((item) => item.variant === "thumbnail");
  const standardAsset = image ? standardImage(state.assets) : undefined;
  const primaryAsset = image ? imagePreview(state.assets) : videoAsset(state.assets, false);

  useEffect(() => {
    if (visible) void model.load();
  }, [model, visible]);

  const tile = useRef<HTMLButtonElement>(null);
  usePictureOnScreen(tile, image ? model : undefined);

  useEffect(() => {
    if (!opening && visible && primaryAsset) {
      model.ensure(primaryAsset);
      if (image && standardAsset && standardAsset.id !== primaryAsset.id) model.ensure(standardAsset);
    }
  }, [model, primaryAsset, standardAsset, image, opening, visible]);

  const targetAsset = image
    ? standardAsset && cachedVariant(standardAsset)
      ? standardAsset
      : undefined
    : thumbAsset && cachedVariant(thumbAsset)
      ? thumbAsset
      : undefined;
  const previewAsset = image && thumbAsset && cachedVariant(thumbAsset) ? thumbAsset : undefined;

  const targetPreview = useAssetPreview(connection, targetAsset, Boolean(targetAsset));
  const previewPreview = useAssetPreview(connection, previewAsset, Boolean(previewAsset));

  const local = image ? sentFile : undefined;
  const working = Boolean((standardAsset && model.working(standardAsset)) || (thumbAsset && model.working(thumbAsset)));
  const hasVisual = Boolean(targetPreview.url || previewPreview.url || local);
  const loading =
    !state.loaded ||
    working ||
    targetPreview.loading ||
    (!targetPreview.url && previewPreview.loading) ||
    (!hasVisual && Boolean(primaryAsset && primaryAsset.state === "pending" && canAutoRetrieve(primaryAsset)));
  const error = targetPreview.error || (!hasVisual ? previewPreview.error || (!loading && state.loaded && !video ? t("media.imageUnavailable") : "") : "");
  const shownVariant = targetPreview.url ? targetAsset?.variant : previewPreview.url ? previewAsset?.variant : undefined;
  const retryAsset = standardAsset && canRetrieve(standardAsset) ? standardAsset : thumbAsset && canRetrieve(thumbAsset) ? thumbAsset : undefined;

  const label =
    extraCount > 0
      ? t("mediaCollage.openTileMore", { index: index + 1, total, more: extraCount })
      : t("mediaCollage.openTile", {
          kind: video ? t("mediaCollage.kindVideo") : t("mediaCollage.kindPhoto"),
          index: index + 1,
          total,
        });

  return (
    <button
      ref={tile}
      type="button"
      className={`media-collage-tile${isTarget ? " is-target-tile" : ""}${selecting ? " is-selecting" : ""}`}
      data-message-id={message.id}
      aria-label={label}
      aria-pressed={selecting ? selected : undefined}
      onClick={() => {
        if (!selecting && !hasVisual && !loading && retryAsset?.state === "pending") {
          void model.retrieve(retryAsset);
          return;
        }
        onActivate();
      }}
      onContextMenu={(event) => {
        event.preventDefault();
        onContextMenu(event.clientX, event.clientY, event.currentTarget);
      }}
      onKeyDown={(event) => {
        if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
          event.preventDefault();
          const rect = event.currentTarget.getBoundingClientRect();
          onContextMenu(rect.left + rect.width / 2, rect.top + rect.height / 2, event.currentTarget);
        }
      }}
    >
      <ProgressiveImage
        src={targetPreview.url}
        previewSrc={previewPreview.url || local || ""}
        blurPreview={Boolean(previewPreview.url)}
        loading={loading}
        upgrading={Boolean(previewPreview.url && !targetPreview.url && standardAsset && model.working(standardAsset))}
        error={error}
        retryable={false}
        compact
        dark={video}
        fit="cover"
        alt=""
        loadingLabel={video ? t("media.loadingVideo") : t("media.loadingImage")}
        imgClassName="media-preview"
        dataMediaVariant={shownVariant}
      />
      {video && !loading && extraCount === 0 && <PlayBadge size="sm" className="video-play" />}
      {extraCount > 0 && (
        <span className="media-collage-more" aria-hidden="true">
          +{extraCount}
        </span>
      )}
      {selecting && (
        <span className={`media-collage-tile-check${selected ? " is-selected" : ""}`} aria-hidden="true">
          {selected && <Icon name="check" />}
        </span>
      )}
    </button>
  );
}

function MediaCollageActions({ messages }: { messages: NativeMessage[] }) {
  const gallery = useMediaViewer();
  const forward = useForward();

  if (forward?.selecting) return null;

  const forwardable = forward?.enabled ? messages.filter(canForwardMessage) : [];
  const downloadable = forward?.downloadEnabled ? messages.filter(canDownloadMessage) : [];
  const selectable = forward && (forward.enabled || forward.downloadEnabled) ? messages.filter((item) => forward.canSelect(item)) : [];
  const hasMenu = Boolean(gallery || selectable.length > 0 || downloadable.length > 0);
  if (forwardable.length === 0 && !hasMenu) return null;

  return (
    <div className="message-actions" role="toolbar" aria-label={t("messageActions.messageActions")}>
      {forwardable.length > 0 && forward && <Button icon="forward" label={t("forward.forward")} onClick={() => forward.forwardMany(forwardable)} />}
      {hasMenu && (
        <MessageMenu>
          {(close) => (
            <>
              {gallery && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    gallery.open(messages[0]);
                    close();
                  }}
                >
                  {messages[0].type === WECHAT_MESSAGE_TYPE.VIDEO ? t("messageActions.openVideo") : t("messageActions.openPhoto")}
                </button>
              )}
              {selectable.length > 0 && forward && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    forward.startSelectMany(selectable);
                    close();
                  }}
                >
                  {t("forward.selectMessages")}
                </button>
              )}
              {downloadable.length > 0 && forward && (
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    forward.downloadMany(downloadable);
                    close();
                  }}
                >
                  {t("mediaCollage.downloadSet")}
                </button>
              )}
            </>
          )}
        </MessageMenu>
      )}
    </div>
  );
}

function MediaCollageTileMenu({
  menuState,
  connection,
  favoriteBusy,
  onClose,
  onRequestRecall,
  onStatus,
}: {
  menuState: TileContextMenuState;
  connection: Connection;
  favoriteBusy: { current: Set<string> };
  onClose: (restoreFocus?: boolean) => void;
  onRequestRecall: (message: NativeMessage) => void;
  onStatus: (text: string, persistent?: boolean) => void;
}) {
  const { message, x, y } = menuState;
  const gallery = useMediaViewer();
  const composer = useReply();
  const forward = useForward();
  const momentComposer = useMomentComposer();
  const recallModel = connection.messageRecall(message);
  const recallState = useSyncExternalStore(recallModel.subscribe, recallModel.snapshot);
  const menuRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const [coords, setCoords] = useState<{ top: number; left: number }>({
    top: Math.max(8, Math.min(y, innerHeight - 240)),
    left: Math.max(8, Math.min(x, innerWidth - 196)),
  });

  useDismissableLayer(true, {
    isInside: (target) => Boolean(menuRef.current?.contains(target)),
    onDismiss: () => onCloseRef.current(false),
    onEscapeDismiss: () => onCloseRef.current(true),
  });

  useLayoutEffect(() => {
    const node = menuRef.current;
    if (node) {
      const rect = node.getBoundingClientRect();
      setCoords({
        top: Math.max(8, Math.min(menuState.y, innerHeight - rect.height - 8)),
        left: Math.max(8, Math.min(menuState.x, innerWidth - rect.width - 8)),
      });
      node.querySelector<HTMLElement>('[role="menuitem"]:not(:disabled)')?.focus();
    }
    const dismiss = () => onCloseRef.current(false);
    window.addEventListener("resize", dismiss);
    document.addEventListener("scroll", dismiss, true);
    return () => {
      window.removeEventListener("resize", dismiss);
      document.removeEventListener("scroll", dismiss, true);
    };
  }, [menuState]);

  const replyable = Boolean(composer?.enabled && canReply(message));
  const forwardable = Boolean(forward?.enabled && canForwardMessage(message));
  const selectable = Boolean(forward && (forward.enabled || forward.downloadEnabled) && forward.canSelect(message));
  const groupPins = useGroupPins();
  const existingPin = groupPins?.canManage && groupPins.groupId === message.threadId ? groupPins.findPin(message) : undefined;
  const canPinTile = Boolean(groupPins?.canManage && groupPins.groupId === message.threadId && (existingPin || isPinnableGroupMessage(message)));
  const favoritable = isFavoritableMessage(message);
  const momentShare = momentComposer ? prefillFromMessage(message) : null;
  const recallable = canRecall(message) || Boolean(recallState.operation);
  const recallLabel = recallState.busy ? t("messageActions.recalling") : recallState.uncertain ? t("messageActions.checkRecall") : t("messageActions.recall");
  const recallDisabled = recallState.busy || (Boolean(recallState.operation) && !recallState.uncertain);

  return createPortal(
    <div
      ref={menuRef}
      role="menu"
      tabIndex={-1}
      aria-label={t("messageActions.messageActions")}
      className="thread-row-menu"
      style={{ top: coords.top, left: coords.left }}
      onKeyDown={(event) => {
        const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')];
        const index = items.indexOf(document.activeElement as HTMLButtonElement);
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          items[(index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
        } else if (event.key === "Escape") {
          event.preventDefault();
          onCloseRef.current(true);
        } else if (event.key === "Tab") {
          event.preventDefault();
          onCloseRef.current(false);
        }
      }}
    >
      {gallery && (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onClose();
            gallery.open(message);
          }}
        >
          {isVideoMessage(message) ? t("messageActions.openVideo") : t("messageActions.openPhoto")}
        </button>
      )}
      {replyable && composer && (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onClose();
            composer.reply(message);
          }}
        >
          {t("messageActions.reply")}
        </button>
      )}
      {forwardable && forward && (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onClose();
            forward.forwardOne(message);
          }}
        >
          {t("forward.forward")}
        </button>
      )}
      {momentShare && momentComposer && (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onClose();
            momentComposer.openComposer(momentShare);
          }}
        >
          {t("moments.shareToMoments")}
        </button>
      )}
      {canPinTile && groupPins && (
        <button
          type="button"
          role="menuitem"
          disabled={groupPins.busy}
          onClick={() => {
            onClose();
            if (existingPin) groupPins.requestUnpin(existingPin);
            else groupPins.requestPin(message);
          }}
        >
          {existingPin ? t("groupPins.unpinFromGroup") : t("groupPins.pinInGroup")}
        </button>
      )}
      {favoritable && (
        <button
          type="button"
          role="menuitem"
          disabled={favoriteBusy.current.has(message.id)}
          onClick={() => {
            onClose();
            if (favoriteBusy.current.has(message.id)) return;
            favoriteBusy.current.add(message.id);
            onStatus(t("favorites.savingToFavorites"), true);
            void connection.session.client
              .addFavorite(message.accountId, { messageId: message.id })
              .then((result) => {
                if (result.outcome === "applied") onStatus(t("favorites.savedToFavorites"));
                else if (result.outcome === "unconfirmed") onStatus(t("favorites.saveUnconfirmedShort"));
                else onStatus(t("favorites.saveRefused"));
              })
              .catch((error) => onStatus(readableError(error)))
              .finally(() => {
                favoriteBusy.current.delete(message.id);
              });
          }}
        >
          {t("favorites.favoriteAction")}
        </button>
      )}
      {selectable && forward && (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onClose();
            forward.startSelect(message);
          }}
        >
          {t("forward.selectMessages")}
        </button>
      )}
      {recallable && (
        <button
          type="button"
          role="menuitem"
          disabled={recallDisabled}
          onClick={() => {
            if (recallState.operation) {
              onClose();
              void recallModel.check().then(() => {
                const after = recallModel.snapshot();
                if (after.operation?.state === "succeeded") {
                  void connection.session.refreshMessage(message.accountId, message.id).catch(() => {});
                } else if (after.error) {
                  onStatus(after.error);
                }
              });
            } else {
              onRequestRecall(message);
            }
          }}
        >
          {recallLabel}
        </button>
      )}
    </div>,
    document.body,
  );
}

function TileRecallDialog({
  message,
  connection,
  onClose,
  onStatus,
}: {
  message: NativeMessage;
  connection: Connection;
  onClose: () => void;
  onStatus: (text: string, persistent?: boolean) => void;
}) {
  const model = connection.messageRecall(message);
  return (
    <RecallConfirmation
      message={message}
      close={onClose}
      confirm={() => {
        onClose();
        const current = connection.session.snapshot();
        const target = current.messages.find((item) => item.id === message.id);
        if (
          current.account === message.accountId &&
          current.selected === message.threadId &&
          target &&
          target.serverId === message.serverId &&
          canRecall(target)
        ) {
          void model.recall().then(() => {
            const after = model.snapshot();
            if (after.operation?.state === "succeeded") {
              void connection.session.refreshMessage(message.accountId, message.id).catch(() => {});
            } else if (after.error) {
              onStatus(after.error);
            }
          });
        }
      }}
    />
  );
}
