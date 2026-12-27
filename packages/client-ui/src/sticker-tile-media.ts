import type { CustomSticker, NativeWeChatClient, StickerPackSticker } from "@agent-wechat/shared";
import { waitStickerJob } from "./sticker-jobs.ts";

/** Browsers cannot display a WXGF original when the hub lacks a decoder. */
export function stickerRepresentation(asset: { contentType?: string | null; preview?: unknown }, reducedMotion: boolean) {
  if (asset.contentType === "image/x-wxgf") return asset.preview ? "preview" : null;
  return reducedMotion && asset.preview ? "preview" : "original";
}

let previewTransfers = 0;
const previewQueue: Array<() => void> = [];
async function previewTransfer<T>(action: () => Promise<T>, signal?: AbortSignal): Promise<T> {
  if (previewTransfers >= 4) await new Promise<void>((resolve) => previewQueue.push(resolve));
  else previewTransfers++;
  try {
    signal?.throwIfAborted();
    return await action();
  } finally {
    const next = previewQueue.shift();
    if (next) next();
    else previewTransfers--;
  }
}

type PackFallback = { waiters: number; download?: Promise<void> };
// A different client may be connected to a different hub with the same account ID.
const packFallbacks = new WeakMap<NativeWeChatClient, Map<string, PackFallback>>();

async function loadPackOriginal(client: NativeWeChatClient, account: string, pack: string, id: string, signal: AbortSignal) {
  signal.throwIfAborted();
  let fallbacks = packFallbacks.get(client);
  if (!fallbacks) packFallbacks.set(client, (fallbacks = new Map()));
  const key = `${account}\0${pack}`;
  let fallback = fallbacks.get(key);
  if (!fallback) fallbacks.set(key, (fallback = { waiters: 0 }));
  fallback.waiters++;
  const readItem = () => previewTransfer(() => client.stickerPackItem(account, pack, id, "en", signal), signal);
  try {
    if (!fallback.download) {
      const { original } = await readItem();
      signal.throwIfAborted();
      if (original?.state === "available") return original;
      // Each waiter has its own signal; neither the submission nor polling belongs to a tile.
      fallback.download ??= previewTransfer(async () => {
        await waitStickerJob(client, account, await client.downloadSticker(account, { packId: pack }, crypto.randomUUID()));
      });
    }
    await fallback.download;
    signal.throwIfAborted();
    const { original } = await readItem();
    signal.throwIfAborted();
    return original;
  } finally {
    // Keep the result for overlapping item lookups, even if the job settles first.
    if (--fallback.waiters === 0) fallbacks.delete(key);
  }
}

/** Read the preview again after acquisition; a finished job does not guarantee available bytes. */
export async function loadStickerPreview(client: NativeWeChatClient, account: string, id: string, signal: AbortSignal) {
  return previewTransfer(async () => {
    await waitStickerJob(client, account, await client.downloadSticker(account, { assetId: id }, crypto.randomUUID(), signal), signal);
    signal.throwIfAborted();
    const current = await client.mediaAsset(account, id);
    if (current.state !== "available") throw new Error("sticker_preview_unavailable");
    return current;
  }, signal);
}

/** Choose a visible tile's thumbnail first, and try the original once if the preview fails. */
export async function loadStickerTileAsset(
  client: NativeWeChatClient,
  account: string,
  item: CustomSticker | StickerPackSticker,
  pack: string | undefined,
  previewFailed: boolean,
  signal: AbortSignal,
) {
  if (pack) {
    if (item.original?.state === "available") return item.original;
    // Pack thumbnails are much smaller than the full animation archive.
    const thumbnail = (item as StickerPackSticker).thumbnail;
    if (!previewFailed && thumbnail) return thumbnail;
    return loadPackOriginal(client, account, pack, item.id, signal);
  }
  return previewTransfer(async () => {
    const current = await client.customSticker(account, item.id, signal);
    if (current.original?.state === "available") return current.original;
    await waitStickerJob(client, account, await client.downloadSticker(account, { stickerId: item.id }, crypto.randomUUID(), signal), signal);
    return (await client.customSticker(account, item.id, signal)).original;
  }, signal);
}
