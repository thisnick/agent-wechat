import type { Favorite } from "@agent-wechat/shared";
import { Maximize2 } from "lucide-react";
import { useState } from "react";
import { ChannelsLiveCard, ChannelsVideoCard } from "../channels-card.tsx";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { MediaDownloadButton } from "../media-download-button.tsx";
import { saveMediaToDisk, suggestMediaFilename } from "../media-download.ts";
import { MediaLightbox } from "../media-lightbox.tsx";
import { isRetryableMediaError, momentErrorMessage } from "../moments/moment-errors.ts";
import { StreamingVideo } from "../streaming-video.tsx";
import { useMediaStreamUrl } from "../use-media-stream.ts";
import { useVisible } from "../visible.tsx";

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

function FavoriteChannelsDownloadButton({
  connection,
  account,
  favoriteId,
  fallbackName,
  className = "",
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  fallbackName?: string | null;
  className?: string;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  async function handleSave() {
    if (saving) return;
    setSaving(true);
    setError("");
    try {
      const filename = suggestMediaFilename({
        kind: "favorite_channels",
        favoriteId,
        fallbackName,
      });
      await saveMediaToDisk({
        connection,
        accountId: account,
        target: { kind: "favorite_channels", favoriteId, variant: "full" },
        filename,
      });
    } catch (err) {
      setError(momentErrorMessage(err));
    } finally {
      setSaving(false);
    }
  }

  return <MediaDownloadButton state={saving ? "saving" : "ready"} error={error} className={className} onClick={() => void handleSave()} />;
}

/**
 * Shared Channels video / live card renderer for saved Channels favorites (`type: "channels"`),
 * reusing `ChannelsVideoCard`, `ChannelsLiveCard`, `MediaLightbox`, `StreamingVideo`, and
 * `MediaDownloadButton` so playback, download, full screen, and unavailable states match chat & Moments.
 */
export function FavoriteChannelsView({ connection, account, favorite }: { connection: Connection; account: string; favorite: Favorite }) {
  const { element, visible } = useVisible<HTMLSpanElement>();
  const [viewerOpen, setViewerOpen] = useState(false);
  const [brokenUrl, setBrokenUrl] = useState("");
  const channels = favoriteChannelsOf(favorite);
  const isLive = channels?.kind === "live";
  const hasCover = Boolean(!isLive && channels?.hasCover);
  const cover = useMediaStreamUrl(connection, account, hasCover ? { kind: "favorite_channels", favoriteId: favorite.id, variant: "thumb" } : null, {
    enabled: visible && hasCover,
  });

  if (isLive && channels) {
    return <ChannelsLiveCard title={channels.description?.trim() || favorite.title} hostName={channels.author} liveStatus={channels.liveStatus} />;
  }

  const coverUrl = cover.url && cover.url !== brokenUrl ? cover.url : "";
  const title = channels?.description?.trim() || favorite.title?.trim() || favorite.description?.trim() || t("sharedLink.wechatChannels");
  const sourceName = channels?.author?.trim() || null;
  const playable = Boolean(channels?.playable);

  return (
    <div className="fav-channels-block">
      <ChannelsVideoCard
        title={title}
        sourceName={sourceName}
        durationSeconds={channels?.durationSeconds}
        thumbnail={coverUrl ? <img src={coverUrl} alt="" onError={() => setBrokenUrl(coverUrl)} /> : undefined}
        loading={hasCover && cover.loading && !coverUrl}
        artRef={element}
        playable={playable}
        onPlay={playable ? () => setViewerOpen(true) : undefined}
        unavailableLabel={playable ? undefined : t("messageSummary.viewInWechat")}
      />

      {playable && (
        <div className="fav-photo-bar">
          <button type="button" className="fav-media-pill-btn fav-video-fullscreen-btn" aria-label={t("media.fullscreen")} onClick={() => setViewerOpen(true)}>
            <Maximize2 size={12} aria-hidden="true" />
            <span>{t("media.fullscreen")}</span>
          </button>
          <FavoriteChannelsDownloadButton connection={connection} account={account} favoriteId={favorite.id} fallbackName={title} />
        </div>
      )}

      {playable && (
        <MediaLightbox
          open={viewerOpen}
          items={[favorite.id]}
          index={0}
          getKey={(id) => `fav-channels:${id}`}
          isImage={() => false}
          getItemLabel={() => title}
          headerInfo={
            <>
              <strong>{sourceName || t("sharedLink.wechatChannels")}</strong>
              <span>{title}</span>
            </>
          }
          headerTools={<FavoriteChannelsDownloadButton connection={connection} account={account} favoriteId={favorite.id} fallbackName={title} />}
          renderStage={() => (
            <StreamingVideo
              connection={connection}
              accountId={account}
              target={{ kind: "favorite_channels", favoriteId: favorite.id, variant: "full" }}
              poster={coverUrl || undefined}
              fillStage
              formatError={momentErrorMessage}
              isRetryable={isRetryableMediaError}
              autoPlay
              controls
              playsInline
              videoClassName="media-preview moments-lightbox-video"
            />
          )}
          renderThumbnail={() => null}
          canPrevious={false}
          canNext={false}
          onMove={() => {}}
          onSelect={() => {}}
          onClose={() => setViewerOpen(false)}
        />
      )}
    </div>
  );
}
