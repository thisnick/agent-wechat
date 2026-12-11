import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { WECHAT_MESSAGE_TYPE, type NativeMessage } from "@agent-wechat/shared";
import { ChannelsDownloadButton } from "./channels-card.tsx";
import type { Connection } from "./connection.ts";
import { formatLocale, t } from "./i18n.ts";
import { suggestMediaFilename } from "./media-download.ts";
import { canStreamVideo, conversationMedia, downloadAsset, isChannelsCard, isVideoMessage, standardImage, videoAsset } from "./media-variants.ts";
import { mergeMessage } from "./session.ts";
import { MediaCard, MediaDownload } from "./media.tsx";
import { useConversationNavigation } from "./conversation-navigation.tsx";
import { MediaLightbox } from "./media-lightbox.tsx";
import { MediaViewerContext } from "./media-viewer-context.ts";

/**
 * The viewer is a view of the address: `id` names the open message, and every
 * way of opening, moving or closing goes through the address.
 */
export type MediaRoute = {
  id: string | null;
  /** Opens the viewer on a message; adds a history entry. */
  open: (id: string) => void;
  /** Shows another item while the viewer stays open. */
  move: (id: string) => void;
  close: () => void;
  /** Leaves the viewer for the message in its conversation. */
  showMessage: (id: string) => void;
  /** The named message is not a viewable item of this conversation. */
  missing: () => void;
};

export function PhotoViewer({ connection, route, children }: { connection: Connection; route: MediaRoute; children: ReactNode }) {
  const state = useSyncExternalStore(connection.session.subscribe, connection.session.snapshot);
  // A message outside the loaded pages (a search result or a link) is fetched once.
  const [fetched, setFetched] = useState<NativeMessage | null>(null);
  const loaded = route.id ? state.messages.find((message) => message.id === route.id) : undefined;
  const selected = loaded ?? (fetched?.id === route.id ? fetched : null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const navigation = useConversationNavigation();
  const request = useRef(0);
  const scoped =
    selected?.accountId === state.account && selected?.threadId === state.selected
      ? (state.messages.find((message) => message.id === selected.id) ?? selected)
      : null;
  const active = scoped && !scoped.recall ? scoped : null;
  const photos = active ? conversationMedia(mergeMessage(state.messages, active), active.accountId, active.threadId) : [];
  const index = photos.findIndex((photo) => photo.id === active?.id);
  const current = photos[index];
  const previous = index > 0 || !!state.nextMessages;
  const next = index >= 0 && index < photos.length - 1;
  function reset() {
    request.current++;
    setLoading(false);
    setError("");
  }
  const unavailable = !!route.id && !!scoped && !current;
  const missing = useRef(route.missing);
  missing.current = route.missing;
  useEffect(() => {
    if (unavailable) missing.current();
  }, [unavailable]);
  useEffect(() => {
    if (!route.id || loaded || fetched?.id === route.id || state.loading || !state.account || !state.selected) return;
    const { account, selected: thread } = state;
    const id = route.id;
    let cancelled = false;
    void (async () => {
      try {
        const message = await connection.session.client.message(account, id);
        if (message.accountId !== account || message.threadId !== thread) throw new Error("Not in this conversation");
        if (!cancelled) setFetched(message);
      } catch {
        if (!cancelled) missing.current();
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [route.id, !!loaded, state.account, state.selected, state.loading]);
  useEffect(() => {
    if (!active) reset();
  }, [!!active]);

  async function move(direction: -1 | 1) {
    if (loading || !current) return;
    setError("");
    if (photos[index + direction]) {
      route.move(photos[index + direction].id);
      return;
    }
    if (direction !== -1 || !state.nextMessages) return;
    await earlier(current);
  }

  async function earlier(anchor: NativeMessage) {
    if (loading) return;
    const generation = ++request.current;
    setLoading(true);
    try {
      // Older photos are discovered through the normal history cursor, without gaps in the chat.
      for (;;) {
        const before = connection.session.snapshot();
        if (!before.nextMessages || before.loading) break;
        await connection.session.older();
        if (generation !== request.current) return;
        const after = connection.session.snapshot();
        if (after.account !== anchor.accountId || after.selected !== anchor.threadId) return;
        const updated = conversationMedia(mergeMessage(after.messages, anchor), anchor.accountId, anchor.threadId);
        const position = updated.findIndex((photo) => photo.id === anchor.id);
        if (position > 0) {
          route.move(updated[position - 1].id);
          return;
        }
        if (after.nextMessages === before.nextMessages) {
          setError(after.error || t("photoViewer.couldnTLoadEarlierMedia"));
          break;
        }
      }
    } finally {
      if (generation === request.current) setLoading(false);
    }
  }

  const headerInfo = current && (
    <>
      <strong>
        {current.direction === "outgoing"
          ? t("photoViewer.you")
          : state.contacts.find((contact) => contact.id === current.senderId)?.displayName ||
            current.senderId ||
            (isVideoMessage(current) ? t("photoViewer.video") : t("photoViewer.photo"))}
      </strong>
      <span aria-live="polite">
        {loading ? t("photoViewer.findingEarlierMedia") : `${index + 1} / ${photos.length}`}
        {current.createdAt &&
          ` · ${new Date(/^\d+$/.test(current.createdAt) ? Number(current.createdAt) * 1000 : current.createdAt).toLocaleString(formatLocale(), {
            month: "short",
            day: "numeric",
            hour: "numeric",
            minute: "2-digit",
          })}`}
        {navigation && <button onClick={() => route.showMessage(current.id)}>{t("photoViewer.showMessage")}</button>}
      </span>
    </>
  );

  return (
    <MediaViewerContext.Provider
      value={{
        open: (message) => {
          setError("");
          setFetched(message);
          route.open(message.id);
        },
      }}
    >
      {children}
      <MediaLightbox
        open={Boolean(active && current)}
        items={photos}
        index={index}
        getKey={(item) => item.id}
        isImage={(item) => item.type === WECHAT_MESSAGE_TYPE.IMAGE}
        getItemLabel={(item, position) => `${isVideoMessage(item) ? t("photoViewer.video") : t("photoViewer.photo")} ${position + 1}`}
        headerInfo={headerInfo}
        headerTools={current ? <PhotoDownload message={current} connection={connection} /> : undefined}
        renderStage={(item) => <MediaCard key={item.id} message={item} connection={connection} viewer />}
        renderThumbnail={(item) => <MediaCard message={item} connection={connection} previewOnly />}
        filmstripLeading={
          state.nextMessages && photos[0] ? (
            <button className="earlier-photos" disabled={loading} onClick={() => void earlier(photos[0])}>
              {t("photoViewer.earlierMedia")}
            </button>
          ) : undefined
        }
        canPrevious={previous}
        canNext={next}
        busy={loading}
        error={error}
        onMove={(direction) => void move(direction)}
        onSelect={(position) => {
          const chosen = photos[position];
          if (chosen) route.move(chosen.id);
        }}
        onClose={route.close}
      />
    </MediaViewerContext.Provider>
  );
}

function PhotoDownload({ message, connection }: { message: NativeMessage; connection: Connection }) {
  const model = connection.incomingMedia.get(message.accountId, message.id);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  useEffect(() => {
    void model.load();
  }, [model]);
  const video = isVideoMessage(message);
  const videoAssets = video ? state.assets.filter((item) => item.kind === "video") : [];
  const pool = video && videoAssets.length > 0 ? videoAssets : state.assets;
  const displayed = video ? (videoAsset(pool, true) ?? pool[0]) : standardImage(pool);
  const target = downloadAsset(pool, displayed);
  if (isChannelsCard(message) && target && canStreamVideo(target)) {
    const filename = suggestMediaFilename({
      kind: "asset",
      assetId: target.id,
      mediaKind: "video",
      filename: target.filename,
      contentType: target.contentType,
      fallbackName: message.link?.description ?? message.link?.title,
    });
    return (
      <ChannelsDownloadButton
        connection={connection}
        account={target.accountId}
        target={{ kind: "asset", assetId: target.id, representation: target.preview ? "preview" : "original" }}
        filename={filename}
      />
    );
  }
  return <MediaDownload model={model} connection={connection} asset={target} />;
}
