import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { NATIVE_MAX_SOURCE_BYTES, type MediaAsset } from "@agent-wechat/shared";
import { desktop, saveDesktopFile } from "../desktop.ts";
import {
  classifyFavoriteMediaError,
  favoriteAssetBlobKey,
  isFavoriteAssetCached,
  resolveFavoriteAssetView,
  selectFavoriteOriginal,
  selectFavoriteThumbnail,
  type FavoriteAssetView,
  type FavoriteItemMediaEntry,
  type FavoriteItemMediaState,
  type FavoriteMediaBlobValue,
  type FavoriteMediaClient,
  type FavoriteMediaErrorInfo,
  type FavoriteMediaStore,
} from "./favorite-media-store.ts";

const EMPTY_STATE: FavoriteItemMediaState = {
  assets: [],
  jobs: {},
  starting: [],
  assetErrors: {},
  loaded: false,
  loading: false,
  error: null,
};

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SNAPSHOT = () => EMPTY_STATE;

export type UseFavoriteItemMediaResult = {
  state: FavoriteItemMediaState;
  thumbnail: MediaAsset | undefined;
  original: MediaAsset | undefined;
  thumbnailView: FavoriteAssetView;
  originalView: FavoriteAssetView;
  download: (asset: MediaAsset) => Promise<void>;
  cancel: (assetId: string) => Promise<void>;
  refresh: () => Promise<void>;
};

/**
 * Subscribe to a favorite data item's media copies, optionally auto-downloading
 * daemon-eligible copies (`autoDownloadAllowed === true`) or a `WeNoteHtmlFile` body.
 */
export function useFavoriteItemMedia(
  store: FavoriteMediaStore,
  account: string,
  favoriteId: number,
  dataId: string | null | undefined,
  options: { enabled?: boolean; autoDownload?: boolean; noteBody?: boolean } = {},
): UseFavoriteItemMediaResult {
  const enabled = options.enabled !== false && Boolean(dataId);
  const autoDownload = options.autoDownload === true;
  const noteBody = options.noteBody === true;
  useSyncExternalStore(store.subscribeInvalidation, () => (enabled && dataId ? store.invalidationRevision(account, favoriteId) : 0));
  const entry: FavoriteItemMediaEntry | null = enabled && dataId && !store.isClosed() ? store.entry(account, favoriteId, dataId) : null;

  const state = useSyncExternalStore(entry ? entry.subscribe : NOOP_SUBSCRIBE, entry ? entry.snapshot : EMPTY_SNAPSHOT);

  useEffect(() => {
    if (!entry) return;
    void entry.load();
  }, [entry]);

  useEffect(() => {
    if (!entry || !state.loaded || state.assets.length === 0) return;
    if (autoDownload) entry.autoDownloadEligible();
    if (noteBody) entry.ensureNoteBody();
  }, [entry, state.loaded, state.assets.length, autoDownload, noteBody]);

  const thumbnail = selectFavoriteThumbnail(state.assets);
  const original = selectFavoriteOriginal(state.assets);
  const thumbnailView = resolveFavoriteAssetView(thumbnail, state);
  const originalView = resolveFavoriteAssetView(original, state);

  const download = useCallback(
    (asset: MediaAsset) => {
      if (!entry) return Promise.resolve();
      return entry.transfer(asset, { automatic: false });
    },
    [entry],
  );

  const cancel = useCallback(
    (assetId: string) => {
      if (!entry) return Promise.resolve();
      return entry.cancel(assetId);
    },
    [entry],
  );

  const refresh = useCallback(() => {
    if (!entry) return Promise.resolve();
    return entry.load(true);
  }, [entry]);

  return {
    state,
    thumbnail,
    original,
    thumbnailView,
    originalView,
    download,
    cancel,
    refresh,
  };
}

export type UseFavoriteAssetBlobResult = {
  url: string;
  contentType: string;
  loading: boolean;
  error: FavoriteMediaErrorInfo | null;
  retry: () => void;
};

/** Acquire a ref-counted Blob URL for one cached favorite media asset, releasing on unmount. */
export function useFavoriteAssetBlob(store: FavoriteMediaStore, asset: MediaAsset | undefined, enabled = true): UseFavoriteAssetBlobResult {
  const cachedAsset = enabled && isFavoriteAssetCached(asset) ? asset : undefined;
  const key = cachedAsset ? favoriteAssetBlobKey(cachedAsset) : "";
  const revision = useSyncExternalStore(store.subscribeInvalidation, () =>
    cachedAsset ? store.invalidationRevision(cachedAsset.accountId, cachedAsset.favoriteId) : 0,
  );
  const [retryNonce, setRetryNonce] = useState(0);
  const loadKey = key ? `${key}#${revision}#${retryNonce}` : "";
  const assetRef = useRef(cachedAsset);
  assetRef.current = cachedAsset;
  const peeked = cachedAsset ? store.peekBlob(cachedAsset) : undefined;
  const [value, setValue] = useState<FavoriteMediaBlobValue | undefined>(peeked);
  const [loading, setLoading] = useState<boolean>(Boolean(cachedAsset && !peeked));
  const [error, setError] = useState<FavoriteMediaErrorInfo | null>(null);

  useEffect(() => {
    const target = loadKey ? assetRef.current : undefined;
    if (!target || store.isClosed()) {
      setValue(undefined);
      setLoading(false);
      setError(null);
      return;
    }
    const currentPeek = store.peekBlob(target);
    setValue(currentPeek);
    setError(null);
    setLoading(!currentPeek);
    let active = true;
    const lease = store.acquireBlob(target);
    void lease.ready
      .then((resolved) => {
        if (!active) return;
        setValue(resolved);
        setLoading(false);
        setError(null);
      })
      .catch((err) => {
        if (!active) return;
        if (err instanceof DOMException && err.name === "AbortError") {
          setLoading(false);
          return;
        }
        setLoading(false);
        setError(classifyFavoriteMediaError(err));
      });
    return () => {
      active = false;
      lease.release();
    };
  }, [store, loadKey]);

  const retry = useCallback(() => {
    setRetryNonce((current) => current + 1);
  }, []);

  const liveValue = cachedAsset ? (value && peeked?.url === value.url ? value : peeked) : undefined;

  return {
    url: liveValue?.url ?? "",
    contentType: liveValue?.contentType ?? "",
    loading: loading || Boolean(cachedAsset && !liveValue && !error && !store.isClosed()),
    error,
    retry,
  };
}

export type UseFavoriteNoteHtmlResult = {
  html: string | null;
  loading: boolean;
  error: FavoriteMediaErrorInfo | null;
  retry: () => void;
};

/**
 * Load a note's `WeNoteHtmlFile` HTML body: lists its media, starts an on-demand
 * download if still `pending`, and reads the decoded HTML once `available`.
 */
export function useFavoriteNoteHtml(
  store: FavoriteMediaStore,
  account: string,
  favoriteId: number,
  bodyDataId: string | null | undefined,
): UseFavoriteNoteHtmlResult {
  const media = useFavoriteItemMedia(store, account, favoriteId, bodyDataId, {
    enabled: Boolean(bodyDataId),
    noteBody: true,
  });
  const revision = useSyncExternalStore(store.subscribeInvalidation, () => (bodyDataId ? store.invalidationRevision(account, favoriteId) : 0));
  const [retryNonce, setRetryNonce] = useState(0);
  const bodyAsset = media.original ?? media.state.assets[0];
  const cachedAsset = isFavoriteAssetCached(bodyAsset) ? bodyAsset : undefined;
  const cacheKey = cachedAsset ? favoriteAssetBlobKey(cachedAsset) : "";
  const loadKey = cacheKey ? `${cacheKey}#${revision}#${retryNonce}` : "";
  const assetRef = useRef(cachedAsset);
  assetRef.current = cachedAsset;
  const [html, setHtml] = useState<string | null>(null);
  const [readLoading, setReadLoading] = useState(false);
  const [readError, setReadError] = useState<FavoriteMediaErrorInfo | null>(null);

  useEffect(() => {
    const target = loadKey ? assetRef.current : undefined;
    if (!target || store.isClosed()) {
      setHtml(null);
      setReadLoading(false);
      setReadError(null);
      return;
    }
    let active = true;
    setReadLoading(true);
    setReadError(null);
    void store
      .readTextContent(target)
      .then((content) => {
        if (!active) return;
        setHtml(content);
        setReadLoading(false);
      })
      .catch((err) => {
        if (!active) return;
        if (err instanceof DOMException && err.name === "AbortError") {
          setReadLoading(false);
          return;
        }
        setReadLoading(false);
        setReadError(classifyFavoriteMediaError(err));
      });
    return () => {
      active = false;
    };
  }, [store, loadKey]);

  const { download, refresh } = media;
  const retry = useCallback(() => {
    if (!bodyDataId) return;
    if (bodyAsset && !isFavoriteAssetCached(bodyAsset)) {
      void download(bodyAsset);
    } else {
      if (bodyAsset) setRetryNonce((current) => current + 1);
      void refresh();
    }
  }, [bodyDataId, bodyAsset, download, refresh]);

  const view = resolveFavoriteAssetView(bodyAsset, media.state);
  const loading = Boolean(bodyDataId) && (view.kind === "loading" || view.kind === "downloading" || readLoading);
  const error =
    readError ?? (view.kind === "expired" || view.kind === "unsupported" || view.kind === "failed" || view.kind === "not_found" ? view.error : null);

  return { html, loading, error, retry };
}

/** Save a verified cached favorite asset using the desktop save dialog or browser download link. */
export async function saveFavoriteAssetToDisk(client: FavoriteMediaClient, asset: MediaAsset, fallbackName = "attachment"): Promise<void> {
  const content = await client.mediaContent(asset.accountId, asset.id, { maxBytes: NATIVE_MAX_SOURCE_BYTES });
  const copy = new Uint8Array(content.bytes.byteLength);
  copy.set(content.bytes);
  const blob = new Blob([copy.buffer], { type: content.contentType || "application/octet-stream" });
  const filename = asset.filename?.trim() || fallbackName;
  if (desktop) {
    await saveDesktopFile(blob, filename);
    return;
  }
  const href = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = href;
  link.download = filename;
  link.click();
  setTimeout(() => URL.revokeObjectURL(href), 30_000);
}
