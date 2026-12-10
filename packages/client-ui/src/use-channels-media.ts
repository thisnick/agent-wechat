import type { Favorite, MediaAsset, Moment, NativeMessage } from "@agent-wechat/shared";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";
import { suggestMediaFilename } from "./media-download.ts";
import { mediaPreviewIdentity } from "./media-preview-cache.ts";
import { cachedVariant, canAutoRetrieve, canRetrieve, isChannelsCard } from "./media-variants.ts";
import { type MediaStreamConnection, type MediaTicketInput, useMediaStreamUrl } from "./use-media-stream.ts";

/** Structured Channels metadata carried on `Favorite.channels` (safe across older daemons). */
export type FavoriteChannelsInfo = {
  kind: "video" | "live";
  objectId: string | null;
  author: string | null;
  description: string | null;
  durationSeconds: number | null;
  width: number | null;
  height: number | null;
  liveStatus: string | null;
  hasCover: boolean;
  playable: boolean;
};

/** Read optional `channels` metadata from a `Favorite` payload (safe across older daemons). */
export function favoriteChannelsOf(favorite?: Favorite | null): FavoriteChannelsInfo | null {
  if (!favorite || typeof favorite !== "object") return null;
  const candidate = (favorite as Favorite & { channels?: FavoriteChannelsInfo | null }).channels;
  return candidate ?? null;
}

export type ChannelsMediaSource =
  | {
      kind: "message";
      connection: Connection;
      message: NativeMessage;
      onOpen?: () => void;
    }
  | {
      kind: "moment";
      connection: Connection;
      account: string;
      post: Moment;
      onOpen?: () => void;
    }
  | {
      kind: "favorite";
      connection: Connection;
      account: string;
      favorite: Favorite;
      onOpen?: () => void;
    };

export type ChannelsMediaState = {
  kind: "video" | "live";
  title: string | null;
  sourceName: string | null;
  durationSeconds: number | null;
  liveStatus: string | null;
  coverUrl: string;
  loading: boolean;
  failed: boolean;
  retry: () => void;
  playable: boolean;
  open: (() => void) | undefined;
  viewerOpen: boolean;
  closeViewer: () => void;
  onCoverError: () => void;
  connection: Connection;
  account: string;
  itemKey: string;
  streamTarget: MediaTicketInput | null;
  downloadFilename: string;
};

type AdapterCoverState = {
  coverUrl: string;
  loading: boolean;
  failed: boolean;
  retry: () => void;
  onCoverError: () => void;
  playable: boolean;
  streamTarget: MediaTicketInput | null;
  downloadFilename: string;
};

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SESSION = { opening: false };
const EMPTY_MEDIA = { loaded: false, assets: [] as MediaAsset[], jobs: {}, error: "" };
const EMPTY_STREAM_CONNECTION: MediaStreamConnection = { session: { client: {} } };

function useMessageChannelsAdapter(
  source: Extract<ChannelsMediaSource, { kind: "message" }> | null,
  visible: boolean,
): AdapterCoverState {
  const opening = useSyncExternalStore(
    source ? source.connection.session.subscribe : NOOP_SUBSCRIBE,
    source ? source.connection.session.snapshot : () => EMPTY_SESSION,
  ).opening;
  const model = source ? source.connection.incomingMedia.get(source.message.accountId, source.message.id) : null;
  const media = useSyncExternalStore(
    model ? model.subscribe : NOOP_SUBSCRIBE,
    model ? model.snapshot : () => EMPTY_MEDIA,
  );
  const thumbnail = media.assets.find((asset) => asset.kind === "image" && asset.variant === "thumbnail");
  const video = media.assets.find((asset) => asset.kind === "video");

  useEffect(() => {
    if (model && visible) void model.load();
  }, [model, visible]);

  useEffect(() => {
    if (model && visible && !opening && thumbnail) model.ensure(thumbnail);
  }, [model, visible, opening, thumbnail]);

  const cache = source?.connection.incomingMedia.previews ?? null;
  const readyAsset = source && thumbnail && cachedVariant(thumbnail) ? thumbnail : undefined;
  const identity = readyAsset ? mediaPreviewIdentity(readyAsset) : "";
  const [retryNonce, setRetryNonce] = useState(0);
  const [brokenUrl, setBrokenUrl] = useState("");
  const loadKey = identity ? `${identity}#${retryNonce}` : "";
  const assetRef = useRef(readyAsset);
  assetRef.current = readyAsset;

  const peeked = cache && readyAsset ? cache.peek(readyAsset) : undefined;
  const [previewUrl, setPreviewUrl] = useState(peeked?.url ?? "");
  const [previewLoading, setPreviewLoading] = useState(Boolean(readyAsset && !peeked));
  const [previewFailed, setPreviewFailed] = useState(false);

  useEffect(() => {
    const target = loadKey ? assetRef.current : undefined;
    if (!cache || !target) {
      setPreviewUrl("");
      setPreviewLoading(false);
      setPreviewFailed(false);
      return;
    }
    const current = cache.peek(target);
    if (current) {
      setPreviewUrl(current.url);
      setPreviewLoading(false);
      setPreviewFailed(false);
    } else {
      setPreviewUrl("");
      setPreviewLoading(true);
      setPreviewFailed(false);
    }
    let active = true;
    const lease = cache.acquire(target);
    void lease.ready
      .then((content) => {
        if (!active) return;
        setPreviewUrl(content.url);
        setPreviewLoading(false);
        setPreviewFailed(false);
      })
      .catch(() => {
        if (!active) return;
        setPreviewUrl("");
        setPreviewLoading(false);
        setPreviewFailed(true);
      });
    return () => {
      active = false;
      lease.release();
    };
  }, [cache, loadKey]);

  const rawUrl = readyAsset ? previewUrl || peeked?.url || "" : "";
  const coverUrl = rawUrl && rawUrl !== brokenUrl ? rawUrl : "";
  const thumbWorking = Boolean(model && thumbnail && model.working(thumbnail));
  const thumbAssetFailed = Boolean(
    media.loaded &&
      thumbnail &&
      !cachedVariant(thumbnail) &&
      !thumbWorking &&
      (thumbnail.state === "failed" || thumbnail.state === "expired" || thumbnail.state === "cancelled"),
  );
  const failed = Boolean(source && !coverUrl && (Boolean(brokenUrl && rawUrl === brokenUrl) || previewFailed || thumbAssetFailed));
  const loading = Boolean(
    source &&
      visible &&
      !coverUrl &&
      !failed &&
      (!media.loaded ||
        Boolean(thumbnail && (thumbWorking || (thumbnail.state === "pending" && canAutoRetrieve(thumbnail)))) ||
        previewLoading),
  );

  const retry = useCallback(() => {
    setBrokenUrl("");
    setPreviewFailed(false);
    setRetryNonce((value) => value + 1);
    if (model && thumbnail && canRetrieve(thumbnail)) {
      void model.retrieve(thumbnail);
    } else if (model && (!media.loaded || media.error)) {
      void model.load(true);
    }
  }, [model, thumbnail, media.loaded, media.error]);

  const onCoverError = useCallback(() => {
    if (rawUrl) setBrokenUrl(rawUrl);
  }, [rawUrl]);

  const playable = Boolean(source && isChannelsCard(source.message) && video);
  const streamTarget: MediaTicketInput | null = video
    ? { kind: "asset", assetId: video.id, representation: video.preview ? "preview" : "original" }
    : null;
  const downloadFilename = source
    ? suggestMediaFilename({
        kind: "asset",
        assetId: video?.id ?? source.message.id,
        mediaKind: "video",
        filename: video?.filename,
        contentType: video?.contentType,
        fallbackName: source.message.link?.description ?? source.message.link?.title,
      })
    : "";

  return { coverUrl, loading, failed, retry, onCoverError, playable, streamTarget, downloadFilename };
}

function useMomentChannelsAdapter(
  source: Extract<ChannelsMediaSource, { kind: "moment" }> | null,
  visible: boolean,
): AdapterCoverState {
  const isLive = Boolean(source && source.post.kind === "channels_live");
  const coverMedia = source && !isLive ? source.post.media[0] : undefined;
  const cache = source?.connection.momentMedia ?? null;
  const account = source?.account ?? "";
  const postId = source?.post.id ?? "";
  const index = coverMedia?.index ?? 0;
  const activeFetch = Boolean(source && cache && visible && !isLive && coverMedia);

  const [retryNonce, setRetryNonce] = useState(0);
  const [brokenUrl, setBrokenUrl] = useState("");
  const peeked = cache && source && coverMedia ? cache.peek(account, postId, index, "thumb") : undefined;
  const [state, setState] = useState<{ url: string; loading: boolean; failed: boolean }>(() => ({
    url: peeked?.url ?? "",
    loading: Boolean(!peeked && activeFetch),
    failed: false,
  }));

  useEffect(() => {
    if (!cache || !source || !coverMedia || !activeFetch) {
      const current = cache && source && coverMedia ? cache.peek(account, postId, index, "thumb") : undefined;
      setState({ url: current?.url ?? "", loading: false, failed: false });
      return;
    }
    const current = cache.peek(account, postId, index, "thumb");
    if (current) {
      setState({ url: current.url, loading: false, failed: false });
    } else {
      setState({ url: "", loading: true, failed: false });
    }
    let active = true;
    const lease = cache.acquire(account, postId, index, "thumb");
    void lease.ready
      .then((value) => {
        if (active) setState({ url: value.url, loading: false, failed: false });
      })
      .catch((error: unknown) => {
        if (!active) return;
        if (error instanceof DOMException && error.name === "AbortError") return;
        setState({ url: "", loading: false, failed: true });
      });
    return () => {
      active = false;
      lease.release();
    };
  }, [cache, source, coverMedia, account, postId, index, activeFetch, retryNonce]);

  const rawUrl = state.url || peeked?.url || "";
  const coverUrl = rawUrl && rawUrl !== brokenUrl ? rawUrl : "";
  const failed = Boolean(source && !isLive && coverMedia && !coverUrl && !state.loading && (state.failed || Boolean(brokenUrl && rawUrl === brokenUrl)));
  const loading = Boolean(source && !isLive && coverMedia && visible && state.loading && !coverUrl && !failed);

  const retry = useCallback(() => {
    setBrokenUrl("");
    setRetryNonce((value) => value + 1);
  }, []);

  const onCoverError = useCallback(() => {
    if (rawUrl) setBrokenUrl(rawUrl);
  }, [rawUrl]);

  const playable = Boolean(source && !isLive && coverMedia && coverMedia.kind === "video" && coverMedia.full);
  const streamTarget: MediaTicketInput | null =
    source && coverMedia ? { kind: "moment", postId: source.post.id, index: coverMedia.index, variant: "full" } : null;
  const downloadFilename = source
    ? suggestMediaFilename({
        kind: "moment",
        postId: source.post.id,
        mediaKind: "video",
        position: 0,
        total: Math.max(1, source.post.media.length),
      })
    : "";

  return { coverUrl, loading, failed, retry, onCoverError, playable, streamTarget, downloadFilename };
}

function useFavoriteChannelsAdapter(
  source: Extract<ChannelsMediaSource, { kind: "favorite" }> | null,
  visible: boolean,
): AdapterCoverState {
  const channels = favoriteChannelsOf(source?.favorite);
  const isLive = channels?.kind === "live";
  const hasCover = Boolean(source && !isLive && channels?.hasCover);
  const [retryNonce, setRetryNonce] = useState(0);
  const [brokenUrl, setBrokenUrl] = useState("");

  const cover = useMediaStreamUrl(
    source?.connection ?? EMPTY_STREAM_CONNECTION,
    source?.account ?? "",
    hasCover && source ? { kind: "favorite_channels", favoriteId: source.favorite.id, variant: "thumb" } : null,
    { enabled: Boolean(visible && hasCover), retryNonce },
  );

  const rawUrl = cover.url;
  const coverUrl = rawUrl && rawUrl !== brokenUrl ? rawUrl : "";
  const failed = Boolean(hasCover && !coverUrl && !cover.loading && (Boolean(cover.error) || Boolean(brokenUrl && rawUrl === brokenUrl)));
  const loading = Boolean(hasCover && visible && cover.loading && !coverUrl && !failed);

  const retry = useCallback(() => {
    setBrokenUrl("");
    setRetryNonce((value) => value + 1);
    cover.retry();
  }, [cover.retry]);

  const onCoverError = useCallback(() => {
    if (rawUrl) setBrokenUrl(rawUrl);
  }, [rawUrl]);

  const playable = Boolean(source && !isLive && channels?.playable);
  const streamTarget: MediaTicketInput | null = source ? { kind: "favorite_channels", favoriteId: source.favorite.id, variant: "full" } : null;
  const fallbackName = channels?.description?.trim() || source?.favorite.title?.trim() || source?.favorite.description?.trim() || null;
  const downloadFilename = source
    ? suggestMediaFilename({
        kind: "favorite_channels",
        favoriteId: source.favorite.id,
        fallbackName,
      })
    : "";

  return { coverUrl, loading, failed, retry, onCoverError, playable, streamTarget, downloadFilename };
}

/**
 * Unified WeChat Channels media hook shared by Chat messages, Moments posts, and Favorites.
 * Normalizes cover loading, failure/retry, playability, and lightbox opening behind one contract
 * so the only per-screen code is addressing the underlying media source.
 */
export function useChannelsMedia(source: ChannelsMediaSource, { visible = true }: { visible?: boolean } = {}): ChannelsMediaState {
  const [viewerOpen, setViewerOpen] = useState(false);

  const msgAdapter = useMessageChannelsAdapter(source.kind === "message" ? source : null, visible);
  const momentAdapter = useMomentChannelsAdapter(source.kind === "moment" ? source : null, visible);
  const favAdapter = useFavoriteChannelsAdapter(source.kind === "favorite" ? source : null, visible);

  const active = source.kind === "message" ? msgAdapter : source.kind === "moment" ? momentAdapter : favAdapter;

  const meta = (() => {
    if (source.kind === "message") {
      return {
        kind: "video" as const,
        title: source.message.link?.description ?? source.message.link?.title ?? null,
        sourceName: source.message.link?.sourceName ?? null,
        durationSeconds: source.message.link?.durationSeconds ?? null,
        liveStatus: null,
        account: source.message.accountId,
        itemKey: `msg-channels:${source.message.id}`,
      };
    }
    if (source.kind === "moment") {
      const isLive = source.post.kind === "channels_live";
      return {
        kind: isLive ? ("live" as const) : ("video" as const),
        title: source.post.share?.title ?? null,
        sourceName: source.post.share?.source ?? null,
        durationSeconds: source.post.media[0]?.durationSeconds ?? null,
        liveStatus: source.post.share?.liveStatus ?? null,
        account: source.account,
        itemKey: `moment-channels:${source.post.id}`,
      };
    }
    const channels = favoriteChannelsOf(source.favorite);
    const isLive = channels?.kind === "live";
    return {
      kind: isLive ? ("live" as const) : ("video" as const),
      title: channels?.description?.trim() || source.favorite.title?.trim() || source.favorite.description?.trim() || null,
      sourceName: channels?.author?.trim() || null,
      durationSeconds: channels?.durationSeconds ?? null,
      liveStatus: channels?.liveStatus ?? null,
      account: source.account,
      itemKey: `fav-channels:${source.favorite.id}`,
    };
  })();

  const onOpen = source.onOpen;
  const open = useCallback(() => {
    if (onOpen) {
      onOpen();
    } else {
      setViewerOpen(true);
    }
  }, [onOpen]);

  const closeViewer = useCallback(() => {
    setViewerOpen(false);
  }, []);

  return {
    ...meta,
    coverUrl: active.coverUrl,
    loading: active.loading,
    failed: active.failed,
    retry: active.retry,
    playable: active.playable,
    open: active.playable ? open : undefined,
    viewerOpen,
    closeViewer,
    onCoverError: active.onCoverError,
    connection: source.connection,
    streamTarget: active.streamTarget,
    downloadFilename: active.downloadFilename,
  };
}
