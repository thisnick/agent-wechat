import {
  type ReactNode,
  type RefObject,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";
import {
  ChevronRight,
  Contact,
  FileText,
  Grid2x2,
  Link2,
  MapPin,
  MessageSquareText,
  Mic,
  Music,
  Radio,
  Smile,
  SquarePlay,
} from "lucide-react";
import type {
  ChatHistory,
  ChatHistoryItem,
  MediaAsset,
  NativeMessage,
} from "@agent-wechat/shared";
import {
  CARD_LINES,
  cardLine,
  historyDates,
  itemDuration,
  itemFullAsset,
  itemKindName,
  itemMediaProblem,
  itemPreviewAsset,
  itemSize,
  itemTime,
  senderInitials,
  spansDays,
} from "./chat-history.ts";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import type { IncomingMedia } from "./media-inbox.ts";
import {
  canAutoRetrieve,
  canRetrieve,
  downloadAsset,
} from "./media-variants.ts";
import { AssetContent, MediaDownload } from "./media.tsx";
import { sharedLinkTarget } from "./shared-link-target.ts";
import { Icon } from "./ui.tsx";
import { useVisible } from "./visible.tsx";
import "./chat-history.css";

/**
 * A forwarded chat history in a conversation: its title and first lines, like the official
 * clients' card. Opening it shows every item in a viewer.
 */
export function ChatHistoryCard({
  message,
  history,
  connection,
}: {
  message: NativeMessage;
  history: ChatHistory;
  connection: Connection;
}) {
  const [open, setOpen] = useState(false);
  const title = history.title?.trim() || t("chatHistory.title");
  return (
    <>
      <button
        type="button"
        className="bubble summary-card chat-history-card"
        aria-label={t("chatHistory.open", { title })}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
      >
        <span className="summary-card-stack">
          <span className="summary-card-title">{emojiText(title)}</span>
          {history.items.slice(0, CARD_LINES).map((item) => (
            <span key={item.id} className="chat-history-card-line">
              {emojiText(cardLine(item))}
            </span>
          ))}
          {!history.items.length && (
            <span className="chat-history-card-line">
              {t("chatHistory.noItems")}
            </span>
          )}
        </span>
        <span className="summary-card-foot">
          <span>{t("chatHistory.label")}</span>
          <ChevronRight
            size={13}
            className="summary-card-chevron"
            aria-hidden="true"
          />
        </span>
      </button>
      {open && (
        <ChatHistoryViewer
          message={message}
          history={history}
          connection={connection}
          close={() => setOpen(false)}
        />
      )}
    </>
  );
}

/** A screen of the viewer: a history's items, or one image or video shown large. */
type Level =
  | {
      kind: "history";
      title: string;
      items: ChatHistoryItem[];
      truncated: boolean;
    }
  | { kind: "photo" | "video"; item: ChatHistoryItem };

function levelTitle(level: Level): string {
  if (level.kind === "history") return level.title;
  return level.item.senderName?.trim() || itemKindName(level.item.kind);
}

/**
 * Every item of a forwarded chat history, in order. A nested history and a large image or
 * video open as a further screen with a way back. There is no selection here: the official
 * client has none in this view either.
 */
export function ChatHistoryViewer({
  message,
  history,
  connection,
  close,
}: {
  message: NativeMessage;
  history: ChatHistory;
  connection: Connection;
  close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const list = useRef<HTMLOListElement>(null);
  // Where each screen below the current one was scrolled to, restored on Back.
  const scrolled = useRef<number[]>([]);
  const [levels, setLevels] = useState<Level[]>(() => [
    {
      kind: "history",
      title: history.title?.trim() || t("chatHistory.title"),
      items: history.items,
      truncated: history.truncated,
    },
  ]);
  const level = levels[levels.length - 1];
  useEffect(() => {
    const target = dialog.current;
    const focused = document.activeElement;
    if (target && !target.open) target.showModal();
    return () => {
      if (target?.open) target.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);
  const opened = useRef(false);
  useLayoutEffect(() => {
    // Only a history screen has a list; a large image or video leaves the ref empty.
    if (list.current) list.current.scrollTop = scrolled.current[levels.length - 1] ?? 0;
    // The control that changed the screen is gone; keep focus in the dialog's heading.
    if (opened.current)
      dialog.current?.querySelector<HTMLButtonElement>(".chat-history-heading button")?.focus();
    opened.current = true;
  }, [levels.length]);
  const push = (next: Level) => {
    scrolled.current = [
      ...scrolled.current.slice(0, levels.length - 1),
      list.current?.scrollTop ?? 0,
    ];
    setLevels([...levels, next]);
  };
  const back = () => {
    if (levels.length > 1) setLevels(levels.slice(0, -1));
  };
  const media = (item: ChatHistoryItem) =>
    connection.incomingMedia.get(message.accountId, message.id, item.id);
  return createPortal(
    <dialog
      ref={dialog}
      className="contact-request-dialog chat-history-dialog"
      aria-label={levelTitle(level)}
      onCancel={(event) => {
        event.preventDefault();
        if (levels.length > 1) back();
        else close();
      }}
      // A browser may close the dialog even after a prevented cancel; keep React in step.
      onClose={close}
      // The dialog is a portal inside the conversation's scroller: scrolling and keys here
      // must not page or scroll the conversation behind it.
      onWheel={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
      onPointerDown={(event) => event.stopPropagation()}
      onTouchStart={(event) => event.stopPropagation()}
      onTouchMove={(event) => event.stopPropagation()}
      onTouchEnd={(event) => event.stopPropagation()}
    >
      <div className="contact-request-heading chat-history-heading">
        {levels.length > 1 && (
          <button
            type="button"
            aria-label={t("chatHistory.back")}
            onClick={back}
          >
            <Icon name="back" />
          </button>
        )}
        <h2>{emojiText(levelTitle(level))}</h2>
        <button type="button" aria-label={t("contactsUi.close")} onClick={close}>
          <Icon name="close" />
        </button>
      </div>
      {level.kind === "history" ? (
        <HistoryItems
          key={levels.length}
          list={list}
          items={level.items}
          truncated={level.truncated}
          media={media}
          connection={connection}
          open={push}
        />
      ) : (
        <LargeMedia
          key={level.item.id}
          item={level.item}
          model={media(level.item)}
          connection={connection}
        />
      )}
    </dialog>,
    document.body,
  );
}

function HistoryItems({
  list,
  items,
  truncated,
  media,
  connection,
  open,
}: {
  list: RefObject<HTMLOListElement | null>;
  items: ChatHistoryItem[];
  /** Limits left items out of the message. Only the top level says so: the message gives no
   * evidence for which nested level lost items. */
  truncated: boolean;
  media: (item: ChatHistoryItem) => IncomingMedia;
  connection: Connection;
  open: (level: Level) => void;
}) {
  const dates = historyDates(items);
  const withDate = spansDays(items);
  return (
    <>
      {dates && <p className="chat-history-dates">{dates}</p>}
      <ol
        ref={list}
        className="chat-history-items"
        aria-label={t("chatHistory.items")}
      >
        {items.map((item) => (
          <li key={item.id} className="chat-history-item" data-item-id={item.id}>
            {/* The history saves a name, not an account whose picture could be shown. */}
            <span className="chat-history-avatar" aria-hidden="true">
              {senderInitials(item.senderName)}
            </span>
            <div className="chat-history-item-body">
              <div className="chat-history-item-meta">
                <b>{emojiText(item.senderName?.trim() || t("chatHistory.unknownSender"))}</b>
                <time dateTime={item.sentAt}>{itemTime(item, withDate)}</time>
              </div>
              <ItemContent
                item={item}
                media={media}
                connection={connection}
                open={open}
              />
            </div>
          </li>
        ))}
      </ol>
      {!items.length && !truncated && (
        <p className="chat-history-note">{t("chatHistory.noItems")}</p>
      )}
      {truncated && (
        <p className="chat-history-note" role="note">
          {t("chatHistory.truncated")}
        </p>
      )}
    </>
  );
}

function ItemContent({
  item,
  media,
  connection,
  open,
}: {
  item: ChatHistoryItem;
  media: (item: ChatHistoryItem) => IncomingMedia;
  connection: Connection;
  open: (level: Level) => void;
}) {
  switch (item.kind) {
    case "text":
      return (
        <p className="chat-history-text">
          {emojiText(item.text?.trim() || item.title?.trim() || "")}
        </p>
      );
    case "image":
      return (
        <ItemThumbnail
          item={item}
          model={media(item)}
          connection={connection}
          open={() => open({ kind: "photo", item })}
        />
      );
    case "video":
      return (
        <ItemThumbnail
          item={item}
          model={media(item)}
          connection={connection}
          open={() => open({ kind: "video", item })}
        />
      );
    case "file":
      return <ItemFile item={item} model={media(item)} connection={connection} />;
    case "chat_history":
      return <NestedHistory item={item} open={open} />;
    case "link":
      return <ItemLink item={item} />;
    default:
      return <LabelledItem item={item} />;
  }
}

/** Starts listing an item's copies once its row is near the viewport. */
function useItemMedia(model: IncomingMedia, active: boolean) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  useEffect(() => {
    if (active) void model.load();
  }, [model, active]);
  return state;
}

/** An image's or video's thumbnail, which opens the item large. */
function ItemThumbnail({
  item,
  model,
  connection,
  open,
}: {
  item: ChatHistoryItem;
  model: IncomingMedia;
  connection: Connection;
  open: () => void;
}) {
  const { element, visible } = useVisible<HTMLDivElement>();
  const state = useItemMedia(model, visible);
  const video = item.kind === "video";
  const asset = itemPreviewAsset(state.assets, item.kind);
  useEffect(() => {
    if (visible && asset) model.ensure(asset);
  }, [model, visible, asset]);
  const duration = video ? itemDuration(item) : null;
  return (
    <div ref={element} className="chat-history-media">
      <button
        type="button"
        className={`chat-history-thumb${video ? " is-video" : ""}`}
        aria-label={video ? t("chatHistory.openVideo") : t("chatHistory.openImage")}
        onClick={open}
      >
        {asset?.state === "available" ? (
          <AssetContent key={asset.id} asset={asset} connection={connection} />
        ) : (
          <MediaPlaceholder
            model={model}
            asset={asset}
            loaded={state.loaded}
            video={video}
          />
        )}
        {video && (
          <span className="video-play">
            <Icon name="play" />
          </span>
        )}
        {duration && <span className="chat-history-duration">{duration}</span>}
      </button>
      <MediaAction model={model} asset={asset} />
      {state.error && <small className="attachment-error">{state.error}</small>}
    </div>
  );
}

/** A copy that isn't shown: loading, or why it can't be. */
function MediaPlaceholder({
  model,
  asset,
  loaded,
  video,
}: {
  model: IncomingMedia;
  asset: MediaAsset | undefined;
  loaded: boolean;
  video: boolean;
}) {
  const working = !!asset && model.working(asset);
  // A video without a thumbnail still opens and plays: show the plain video placeholder.
  const problem =
    working || (video && !asset && loaded) ? null : itemMediaProblem(asset, loaded);
  const loading = !loaded || working;
  return (
    <span
      className="media-placeholder chat-history-placeholder"
      role="status"
      aria-label={
        problem ??
        (loading
          ? t("chatHistory.loadingMedia")
          : video
            ? t("chatHistory.kindVideo")
            : t("chatHistory.kindImage"))
      }
    >
      <Icon name={problem ? "image-off" : video ? "play" : "image"} />
      {loading ? (
        <span className="media-spinner" />
      ) : problem ? (
        <span className="chat-history-problem">{problem}</span>
      ) : null}
    </span>
  );
}

/**
 * Load for a copy not fetched automatically, or Retry for one that failed. `load` false
 * leaves out Load where opening the view already fetches the copy.
 */
function MediaAction({
  model,
  asset,
  load = true,
  automatic = true,
}: {
  model: IncomingMedia;
  asset: MediaAsset | undefined;
  load?: boolean;
  /** False where nothing fetches a pending copy on its own, so Load is always offered. */
  automatic?: boolean;
}) {
  useSyncExternalStore(model.subscribe, model.snapshot);
  if (!asset || model.working(asset) || !canRetrieve(asset)) return null;
  if (asset.state === "pending" && (!load || (automatic && canAutoRetrieve(asset)))) return null;
  return (
    <button
      type="button"
      className="chat-history-retry"
      onClick={() => void model.retrieve(asset)}
    >
      {asset.state === "pending" ? t("chatHistory.load") : t("chatHistory.retry")}
    </button>
  );
}

/** An image or video shown large: its full copy, fetched on opening, and a Download action. */
function LargeMedia({
  item,
  model,
  connection,
}: {
  item: ChatHistoryItem;
  model: IncomingMedia;
  connection: Connection;
}) {
  const state = useItemMedia(model, true);
  const full = itemFullAsset(state.assets);
  const thumbnail = state.assets.find((asset) => asset.variant === "thumbnail");
  // Opening the screen asks for the full copy once. A cancelled or failed copy then waits for
  // Load or Retry instead of being requested again.
  const [asked, setAsked] = useState(false);
  useEffect(() => {
    if (asked || full?.state !== "pending" || !canRetrieve(full)) return;
    setAsked(true);
    void model.retrieve(full);
  }, [model, full, asked]);
  const shown =
    full?.state === "available"
      ? full
      : thumbnail?.state === "available"
        ? thumbnail
        : undefined;
  const working = !!full && model.working(full);
  const problem = full ? itemMediaProblem(full, state.loaded) : null;
  const time = itemTime(item, true);
  return (
    <div className="chat-history-large">
      <div className="chat-history-large-media">
        {shown ? (
          <AssetContent key={shown.id} asset={shown} connection={connection} />
        ) : (
          <MediaPlaceholder
            model={model}
            asset={full ?? thumbnail}
            loaded={state.loaded}
            video={item.kind === "video"}
          />
        )}
        <MediaAction model={model} asset={full} load={asked} automatic={false} />
        {shown && shown !== full && (working || !state.loaded) && (
          <span className="chat-history-large-status" role="status">
            <span className="media-spinner" aria-hidden="true" />
            {item.kind === "video"
              ? t("chatHistory.loadingVideo")
              : t("chatHistory.loadingOriginal")}
          </span>
        )}
        {shown && shown !== full && !working && problem && (
          <span className="chat-history-large-status" role="status">
            {problem}
          </span>
        )}
      </div>
      <div className="chat-history-large-foot">
        {time && <time dateTime={item.sentAt}>{time}</time>}
        {state.loaded && (
          <MediaDownload
            asset={downloadAsset(state.assets, full)}
            model={model}
            connection={connection}
          />
        )}
      </div>
      {state.error && <small className="attachment-error">{state.error}</small>}
    </div>
  );
}

/** A file's name and advertised size, with the same Download action as a file message. */
function ItemFile({
  item,
  model,
  connection,
}: {
  item: ChatHistoryItem;
  model: IncomingMedia;
  connection: Connection;
}) {
  const { element, visible } = useVisible<HTMLDivElement>();
  const state = useItemMedia(model, visible);
  const asset = itemFullAsset(state.assets);
  const problem = asset && model.working(asset) ? null : itemMediaProblem(asset, state.loaded);
  const size = itemSize(item);
  return (
    <div ref={element} className="chat-history-file">
      <div className="attachment-file">
        <Icon name="file" />
        <span>
          <strong>{emojiText(item.title?.trim() || itemKindName("file"))}</strong>
          <small>
            {[size, problem].filter(Boolean).join(" · ") || t("chatHistory.sizeUnknown")}
          </small>
        </span>
      </div>
      {!state.loaded ? (
        <span className="chat-history-file-status" role="status">
          <span className="media-spinner" aria-hidden="true" />
          <span className="sr-only">{t("chatHistory.loadingMedia")}</span>
        </span>
      ) : (
        asset && (
          <MediaDownload asset={asset} model={model} connection={connection} />
        )
      )}
      {state.error && <small className="attachment-error">{state.error}</small>}
    </div>
  );
}

function NestedHistory({
  item,
  open,
}: {
  item: ChatHistoryItem;
  open: (level: Level) => void;
}) {
  const title = item.title?.trim() || itemKindName("chat_history");
  const lines = (item.items ?? []).slice(0, 2);
  const content = (
    <>
      <span className="chat-history-row-icon" aria-hidden="true">
        <MessageSquareText size={17} />
      </span>
      <span className="chat-history-row-copy">
        <strong>{emojiText(title)}</strong>
        {lines.map((line) => (
          <small key={line.id}>{emojiText(cardLine(line))}</small>
        ))}
        {item.unavailable && (
          <small>
            {item.unavailable === "depth_limit"
              ? t("chatHistory.nestedTooDeep")
              : t("chatHistory.nestedUnavailable")}
          </small>
        )}
      </span>
    </>
  );
  if (!item.items)
    return <div className="chat-history-row is-unavailable">{content}</div>;
  return (
    <button
      type="button"
      className="chat-history-row is-interactive"
      aria-label={t("chatHistory.open", { title })}
      onClick={() =>
        open({
          kind: "history",
          title,
          items: item.items ?? [],
          truncated: false,
        })
      }
    >
      {content}
      <ChevronRight size={15} className="summary-card-chevron" aria-hidden="true" />
    </button>
  );
}

function ItemLink({ item }: { item: ChatHistoryItem }) {
  const target = sharedLinkTarget(item.url ?? null);
  const content = (
    <RowContent
      icon={<Link2 size={17} />}
      label={itemKindName("link")}
      title={item.title}
      detail={item.text}
      host={target?.host}
    />
  );
  return target ? (
    <a
      className="chat-history-row is-interactive"
      href={target.href}
      target="_blank"
      rel="noopener noreferrer"
    >
      {content}
    </a>
  ) : (
    <div className="chat-history-row">{content}</div>
  );
}

const KIND_ICONS: Partial<Record<ChatHistoryItem["kind"], ReactNode>> = {
  voice: <Mic size={17} />,
  location: <MapPin size={17} />,
  music: <Music size={17} />,
  contact_card: <Contact size={17} />,
  mini_program: <Grid2x2 size={17} />,
  note: <FileText size={17} />,
  channels: <SquarePlay size={17} />,
  channels_live: <Radio size={17} />,
  sticker: <Smile size={17} />,
};

/** Any other item: its kind, and its title and text when it has them. */
function LabelledItem({ item }: { item: ChatHistoryItem }) {
  return (
    <div className="chat-history-row">
      <RowContent
        icon={KIND_ICONS[item.kind] ?? <MessageSquareText size={17} />}
        label={itemKindName(item.kind)}
        title={item.title}
        detail={item.text}
      />
    </div>
  );
}

function RowContent({
  icon,
  label,
  title,
  detail,
  host,
}: {
  icon: ReactNode;
  label: string;
  title?: string;
  detail?: string;
  host?: string;
}) {
  const heading = title?.trim();
  const text = detail?.trim();
  return (
    <>
      <span className="chat-history-row-icon" aria-hidden="true">
        {icon}
      </span>
      <span className="chat-history-row-copy">
        <strong>{emojiText(heading || label)}</strong>
        {text && text !== heading && <small>{emojiText(text)}</small>}
        <small className="chat-history-row-kind">
          {host ? t("chatHistory.kindWithHost", { label, host }) : label}
        </small>
      </span>
    </>
  );
}
