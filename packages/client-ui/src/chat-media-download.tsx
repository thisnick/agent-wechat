import type { MediaAsset } from "@agent-wechat/shared";
import { useState, useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";
import { fileSize } from "./file-size.ts";
import { t } from "./i18n.ts";
import { MediaDownloadButton } from "./media-download-button.tsx";
import { saveMediaToDisk, suggestMediaFilename } from "./media-download.ts";
import type { IncomingMedia } from "./media-inbox.ts";
import { cachedVariant, canRetrieve } from "./media-variants.ts";
import { readableError } from "./session.ts";

export function MediaDownload({ asset, model, connection }: { asset?: MediaAsset; model: IncomingMedia; connection: Connection }) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  if (!asset) return null;
  const standard = state.assets.find(
    (item) => item.kind === asset.kind && item.variant === (asset.kind === "video" ? "normal" : "standard") && (cachedVariant(item) || canRetrieve(item)),
  );
  const fallback = asset.variant === "original" && !cachedVariant(asset) ? standard : undefined;
  return (
    <>
      {fallback && <MediaDownloadAction key={fallback.id} asset={fallback} model={model} connection={connection} />}
      {(!fallback || canRetrieve(asset) || model.working(asset)) && <MediaDownloadAction key={asset.id} asset={asset} model={model} connection={connection} />}
    </>
  );
}

function MediaDownloadAction({ asset, model, connection }: { asset: MediaAsset; model: IncomingMedia; connection: Connection }) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const ready = cachedVariant(asset);
  const working = model.working(asset);
  const job = state.jobs[asset.id];
  const original = asset.variant === "original";
  const downloadBytes =
    (ready && !original && asset.kind === "image" ? asset.preview?.byteLength : null) ?? asset.byteLength ?? asset.advertisedByteLength ?? job?.totalBytes;
  const quality = original ? "original" : asset.kind === "image" || asset.kind === "video" ? "standard" : "";
  const label = saving
    ? t("media.saving")
    : working
      ? original
        ? t("media.gettingOriginal")
        : t("media.downloading")
      : ready
        ? t("media.download")
        : original && canRetrieve(asset)
          ? t("media.getOriginal")
          : canRetrieve(asset)
            ? t("media.download")
            : original
              ? t("media.originalUnavailable")
              : t("media.downloadUnavailable");
  const progress = job?.totalBytes ? Math.min(100, Math.round((job.completedBytes / job.totalBytes) * 100)) : undefined;

  async function save() {
    if (!asset || saving || working) return;
    if (!ready) {
      void model.retrieve(asset);
      return;
    }
    setSaving(true);
    setError("");
    try {
      // Original downloads keep source bytes even when the viewer uses a preview.
      const representation = !original && asset.preview && asset.kind === "image" ? "preview" : "original";
      const filename = suggestMediaFilename({
        kind: "asset",
        assetId: asset.id,
        mediaKind: asset.kind,
        filename: representation === "preview" ? asset.preview?.filename : asset.filename,
        contentType: representation === "preview" ? asset.preview?.contentType : asset.contentType,
      });
      await saveMediaToDisk({
        connection,
        accountId: asset.accountId,
        target: { kind: "asset", assetId: asset.id, representation },
        filename,
      });
    } catch (err) {
      setError(readableError(err));
    } finally {
      setSaving(false);
    }
  }

  const buttonState = saving ? "saving" : working ? "downloading" : ready ? "ready" : canRetrieve(asset) ? "pending" : "unavailable";
  return (
    <MediaDownloadButton
      state={buttonState}
      label={label}
      icon={original && !ready ? "cloud-download" : "download"}
      progress={progress}
      progressLabel={original ? t("media.originalDownloadProgress") : t("media.downloadProgress")}
      canCancel={Boolean(job && !job.cancelRequested)}
      cancelling={Boolean(job?.cancelRequested)}
      cancelLabel={original ? t("media.cancelOriginalDownload") : t("media.cancelDownload")}
      onCancel={() => {
        void model.cancel(asset).catch((err) => setError(readableError(err)));
      }}
      disclosure={
        <>
          {quality ? (quality === "original" ? t("media.original") : t("media.compressed")) : asset.filename || t("media.file2")}
          {downloadBytes ? ` · ${fileSize(downloadBytes)}` : t("media.sizeUnknown")}
          {quality === "standard" && !state.assets.some((item) => item.variant === "original") ? t("media.originalUnavailable2") : ""}
          {!ready && canRetrieve(asset) ? (original ? t("media.makeOriginalAvailableDownload") : t("media.makeAvailableDownload")) : ""}
        </>
      }
      error={error}
      onClick={() => void save()}
    />
  );
}
