// Choosing which of a message's attachments to deliver, and preparing an image for the model.
import { getImageMetadata, resizeToJpeg, IMAGE_REDUCE_QUALITY_STEPS } from "openclaw/plugin-sdk/media-runtime";
import type { MediaAsset, MediaVariant } from "@agent-wechat/shared";
import type { WeChatAttachment } from "./media-delivery.ts";

/** The attachment kind a message type delivers. */
export function kind(type: number): WeChatAttachment["kind"] | undefined {
  return type === 3 || type === 47 ? "image" : type === 34 ? "audio" : type === 43 ? "video" : type === 49 ? "file" : undefined;
}
/** The best available asset for a message type, or the one of the requested quality. */
export function select(assets: MediaAsset[], type: number, quality: MediaVariant = "best"): MediaAsset | undefined {
  const preferred = type === 34 ? ["normal"] : type === 43 ? ["normal", "original"] : ["original", "standard", "thumbnail", "encoded"];
  const rank = (asset: MediaAsset) => {
    const index = preferred.indexOf(asset.actualVariant ?? asset.variant);
    return index < 0 ? preferred.length : index;
  };
  return [...assets]
    .sort((a, b) => rank(a) - rank(b))
    .find(
      (asset) =>
        asset.state === "available" &&
        (quality === "best" ? type !== 34 || (asset.actualVariant ?? asset.variant) === "normal" : (asset.actualVariant ?? asset.variant) === quality),
    );
}
/** An image the model can take: PNG or JPEG within the configured side and 5 MB, else a JPEG still. */
export async function prepareImageRepresentation(bytes: Buffer, mime: string, cfg: any): Promise<{ bytes: Buffer; mime: string; preview: boolean }> {
  const configured = cfg?.agents?.defaults?.imageMaxDimensionPx;
  const side = typeof configured === "number" && Number.isFinite(configured) ? Math.max(1, Math.min(1200, Math.floor(configured))) : 1200;
  const metadata = await getImageMetadata(bytes);
  if (!metadata?.width || !metadata.height) throw Error("Native model image dimensions are unavailable");
  if (["image/png", "image/jpeg"].includes(mime) && metadata.width <= side && metadata.height <= side && bytes.length <= 5 * 1024 * 1024)
    return { bytes, mime, preview: false };
  for (const quality of IMAGE_REDUCE_QUALITY_STEPS) {
    const prepared = await resizeToJpeg({ buffer: bytes, maxSide: side, quality, withoutEnlargement: true });
    if (prepared.length <= 5 * 1024 * 1024) return { bytes: prepared, mime: "image/jpeg", preview: true };
  }
  throw Error("Native model image representation exceeds its bound");
}
