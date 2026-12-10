import { useEffect, useState, useSyncExternalStore } from "react";
import { WECHAT_APP_SUBTYPE, type MediaAsset, type NativeMessage } from "@agent-wechat/shared";
import { Link2, ArrowUpRight, BookOpen } from "lucide-react";
import { isArticleLink } from "./article-reader.ts";
import { ArticleReaderDialog } from "./article-reader.tsx";
import { ChannelsVideoCard } from "./channels-card.tsx";
import { sharedLinkTarget } from "./shared-link-target.ts";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { cachedVariant, isChannelsCard } from "./media-variants.ts";
import { useMediaViewer } from "./media-viewer-context.ts";
import { mediaPreviewIdentity } from "./media-preview-cache.ts";
import { useVisible } from "./visible.tsx";
import "./shared-link.css";
import { emojiText } from "./emoji-text.ts";

export function SharedLink({ message, connection, compact = false }: { message: NativeMessage; connection: Connection; compact?: boolean }) {
  const link = message.link!;
  const { element, visible } = useVisible<HTMLSpanElement>();
  const opening = useSyncExternalStore(connection.session.subscribe, connection.session.snapshot).opening;
  const model = connection.incomingMedia.get(message.accountId, message.id);
  const media = useSyncExternalStore(model.subscribe, model.snapshot);
  const thumbnail = media.assets.find((asset) => asset.kind === "image" && asset.variant === "thumbnail");
  useEffect(() => {
    if (visible) void model.load();
  }, [model, visible]);
  useEffect(() => {
    if (visible && !opening && thumbnail) model.ensure(thumbnail);
  }, [model, visible, opening, thumbnail]);
  const gallery = useMediaViewer();
  const [reading, setReading] = useState(false);
  const channels = message.appMessageType === WECHAT_APP_SUBTYPE.CHANNELS_VIDEO;
  if (channels) {
    const video = isChannelsCard(message) && media.assets.some((asset) => asset.kind === "video");
    return (
      <ChannelsVideoCard
        title={link.description}
        sourceName={link.sourceName}
        durationSeconds={link.durationSeconds}
        thumbnail={<LinkThumbnail asset={thumbnail} connection={connection} />}
        artRef={element}
        playable={video}
        onPlay={gallery ? () => gallery.open(message) : undefined}
        compact={compact}
      />
    );
  }
  const target = sharedLinkTarget(link.url);
  const title = link.title?.trim() || target?.host || t("sharedLink.sharedLink");
  const content = (
    <>
      <span className="shared-link-art" ref={element} aria-hidden="true">
        <LinkThumbnail asset={thumbnail} connection={connection} />
      </span>
      <span className="shared-link-copy">
        <strong>{emojiText(title)}</strong>
        {!compact && link.description?.trim() && <span className="shared-link-description">{emojiText(link.description!)}</span>}
        <span className="shared-link-source">
          <span>{target?.host || link.sourceName || t("sharedLink.sharedLink")}</span>
          {!compact && target && <ArrowUpRight aria-hidden="true" size={14} />}
        </span>
      </span>
    </>
  );
  // The quote itself handles navigation. Keep its card presentational rather
  // than putting an external-link target inside the jump-to-message control.
  return compact ? (
    <div className="shared-link-card compact-link-card">{content}</div>
  ) : target && isArticleLink(message) ? (
    // An Official Account article opens outside like any link, and can be read here too.
    <>
      <div className="bubble shared-link-card article-link-card">
        <a
          className="shared-link-main"
          href={target.href}
          target="_blank"
          rel="noopener noreferrer"
          aria-label={t("sharedLink.open", { title, host: target.host })}
        >
          {content}
        </a>
        <button
          type="button"
          className="shared-link-read"
          aria-haspopup="dialog"
          aria-label={t("articleReader.readTitle", { title })}
          onClick={() => setReading(true)}
        >
          <BookOpen aria-hidden="true" size={14} />
          {t("articleReader.read")}
        </button>
      </div>
      {reading && <ArticleReaderDialog message={message} connection={connection} close={() => setReading(false)} />}
    </>
  ) : target ? (
    <a
      className="bubble shared-link-card"
      href={target.href}
      target="_blank"
      rel="noopener noreferrer"
      aria-label={t("sharedLink.open", { title, host: target.host })}
    >
      {content}
    </a>
  ) : (
    <div className="bubble shared-link-card">{content}</div>
  );
}

function LinkThumbnail({ asset, connection }: { asset?: MediaAsset; connection: Connection }) {
  const [url, setUrl] = useState("");
  const cache = connection.incomingMedia.previews;
  const identity = asset ? mediaPreviewIdentity(asset) : "";
  useEffect(() => {
    setUrl("");
    if (!asset || !cachedVariant(asset)) return;
    let active = true;
    const lease = cache.acquire(asset);
    void lease.ready
      .then((content) => {
        if (active) setUrl(content.url);
      })
      .catch(() => {});
    return () => {
      active = false;
      lease.release();
    };
  }, [cache, identity]);
  return url ? <img src={url} alt="" onError={() => setUrl("")} /> : <Link2 strokeWidth={1.5} />;
}
