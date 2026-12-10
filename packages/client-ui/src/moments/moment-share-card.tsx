import type { Moment, MomentKind, MomentShare } from "@agent-wechat/shared";
import { ArrowUpRight, BookOpen, FileText, Layers, Link2, Music, Newspaper, Radio } from "lucide-react";
import { useState } from "react";
import { isArticleUrl } from "../article-reader.ts";
import { ArticleReaderDialog } from "../article-reader.tsx";
import { ChannelsLiveCard, ChannelsVideoCard } from "../channels-card.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { useVisible } from "../visible.tsx";
import { safeMomentShareTarget } from "./moment-helpers.ts";
import { MomentMediaTile, useMomentMedia } from "./moment-media.tsx";

type ShareCardKind = Exclude<MomentKind, "text" | "images" | "video">;

/**
 * Renders every non-photo/non-video `MomentKind` without badge clutter:
 * - `article`: editorial cover card
 * - `channels`, `channels_live`: shared chat Channels cards (`ChannelsVideoCard` / `ChannelsLiveCard`)
 * - `link`, `lite_app`, `mini_program`, `note`, `music`, `ting_listen`, `ting_category`: compact horizontal card
 * - `other`: quiet unsupported row
 */
export function MomentShareCard({
  connection,
  account,
  post,
  onOpenLightbox,
}: {
  connection: Connection;
  account: string;
  post: Moment;
  onOpenLightbox?: (index: number) => void;
}) {
  if (post.kind === "text" || post.kind === "images" || post.kind === "video") return null;
  const kind: ShareCardKind = post.kind;

  if (kind === "other" || !post.share) {
    return (
      <div className="moments-unsupported" role="note">
        {t("moments.unsupportedPost")}
      </div>
    );
  }

  switch (kind) {
    case "article":
      return <EditorialArticleCard connection={connection} account={account} post={post} share={post.share} />;
    case "channels":
      return <MomentChannelsVideoCard connection={connection} account={account} post={post} share={post.share} onOpenLightbox={onOpenLightbox} />;
    case "channels_live":
      return <ChannelsLiveCard title={post.share.title} hostName={post.share.source} liveStatus={post.share.liveStatus} />;
    case "link":
    case "lite_app":
    case "mini_program":
    case "note":
    case "music":
    case "ting_listen":
    case "ting_category":
      return <CompactShareCard connection={connection} account={account} post={post} share={post.share} kind={kind} />;
    default: {
      const exhaustive: never = kind;
      return exhaustive;
    }
  }
}

function MomentChannelsVideoCard({
  connection,
  account,
  post,
  share,
  onOpenLightbox,
}: {
  connection: Connection;
  account: string;
  post: Moment;
  share: MomentShare;
  onOpenLightbox?: (index: number) => void;
}) {
  const { element, visible } = useVisible<HTMLSpanElement>();
  const coverMedia = post.media[0];
  const thumb = useMomentMedia(connection, account, post.id, coverMedia?.index ?? 0, "thumb", visible && Boolean(coverMedia));
  const [brokenUrl, setBrokenUrl] = useState("");
  const coverUrl = thumb.url && thumb.url !== brokenUrl ? thumb.url : "";
  const playable = Boolean(coverMedia && coverMedia.kind === "video" && coverMedia.full && onOpenLightbox);

  return (
    <ChannelsVideoCard
      title={share.title}
      sourceName={share.source}
      durationSeconds={coverMedia?.durationSeconds}
      thumbnail={coverUrl ? <img src={coverUrl} alt="" onError={() => setBrokenUrl(coverUrl)} /> : undefined}
      loading={Boolean(coverMedia) && thumb.loading && !coverUrl}
      artRef={element}
      playable={playable}
      onPlay={playable ? () => onOpenLightbox?.(0) : undefined}
    />
  );
}

function EditorialArticleCard({ connection, account, post, share }: { connection: Connection; account: string; post: Moment; share: MomentShare }) {
  const [reading, setReading] = useState(false);
  const target = safeMomentShareTarget(share.url);
  const readableArticle = Boolean(target && isArticleUrl(share.url));
  const coverMedia = post.media[0];
  const sourceLine = [share.source, t("moments.kindArticle")].filter(Boolean).join(" · ");
  const title = share.title.trim() || target?.host || t("moments.kindArticle");

  const body = (
    <>
      {coverMedia && (
        <div className="moments-editorial-cover">
          <MomentMediaTile connection={connection} account={account} postId={post.id} index={coverMedia.index} variant="thumb" alt="" />
        </div>
      )}
      <div className="moments-editorial-body">
        <span className="moments-editorial-source">
          <Newspaper size={13} strokeWidth={1.7} aria-hidden="true" />
          <span>{emojiText(sourceLine)}</span>
          {target && !readableArticle && <ArrowUpRight size={14} strokeWidth={1.7} className="moments-share-arrow" aria-hidden="true" />}
        </span>
        <strong className="moments-editorial-title">{emojiText(title)}</strong>
      </div>
    </>
  );

  if (target && readableArticle) {
    return (
      <>
        <div className="moments-editorial-card is-article">
          <button type="button" className="moments-editorial-main" aria-haspopup="dialog" aria-label={title} onClick={() => setReading(true)}>
            {body}
          </button>
          <div className="moments-article-actions">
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
            <a className="moments-article-original" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
              <span>{t("articleReader.openOriginal")}</span>
              <ArrowUpRight aria-hidden="true" size={14} />
            </a>
          </div>
        </div>
        {reading && (
          <ArticleReaderDialog
            source={{ kind: "moment", accountId: account, momentId: post.id }}
            fallbackTitle={title}
            fallbackSource={share.source}
            fallbackUrl={target.href}
            connection={connection}
            close={() => setReading(false)}
          />
        )}
      </>
    );
  }

  if (target) {
    return (
      <a className="moments-editorial-card is-link" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
        {body}
      </a>
    );
  }
  return <div className="moments-editorial-card">{body}</div>;
}

function CompactShareCard({
  connection,
  account,
  post,
  share,
  kind,
}: {
  connection: Connection;
  account: string;
  post: Moment;
  share: MomentShare;
  kind: "link" | "lite_app" | "mini_program" | "note" | "music" | "ting_listen" | "ting_category";
}) {
  const [reading, setReading] = useState(false);
  const target = safeMomentShareTarget(share.url);
  const readableArticle = Boolean(kind === "link" && target && isArticleUrl(share.url));
  const coverMedia = post.media[0];
  const title = share.title.trim() || target?.host || compactKindLabel(kind);
  const metaLine = compactMetaLine(kind, share, target?.host);
  const isAudio = kind === "music" || kind === "ting_listen" || kind === "ting_category";

  const content = (
    <>
      <div className={`moments-compact-art${isAudio ? " is-audio" : ""}`} aria-hidden="true">
        {coverMedia ? (
          <MomentMediaTile connection={connection} account={account} postId={post.id} index={coverMedia.index} variant="thumb" alt="" compact />
        ) : (
          <CompactKindIcon kind={kind} />
        )}
      </div>
      <div className="moments-compact-copy">
        <strong>{emojiText(title)}</strong>
        {metaLine && <span className="moments-compact-meta">{emojiText(metaLine)}</span>}
      </div>
      {target && !readableArticle && (
        <span className="moments-compact-trail" aria-hidden="true">
          <ArrowUpRight size={15} strokeWidth={1.7} />
        </span>
      )}
    </>
  );

  if (target && readableArticle) {
    return (
      <>
        <div className="moments-editorial-card is-article">
          <button type="button" className="moments-compact-card is-link moments-compact-trigger" aria-haspopup="dialog" aria-label={title} onClick={() => setReading(true)}>
            {content}
          </button>
          <div className="moments-article-actions">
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
            <a className="moments-article-original" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
              <span>{t("articleReader.openOriginal")}</span>
              <ArrowUpRight aria-hidden="true" size={14} />
            </a>
          </div>
        </div>
        {reading && (
          <ArticleReaderDialog
            source={{ kind: "moment", accountId: account, momentId: post.id }}
            fallbackTitle={title}
            fallbackSource={share.source}
            fallbackUrl={target.href}
            connection={connection}
            close={() => setReading(false)}
          />
        )}
      </>
    );
  }

  if (target) {
    return (
      <a className="moments-compact-card is-link" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
        {content}
      </a>
    );
  }
  return <div className="moments-compact-card">{content}</div>;
}

function CompactKindIcon({ kind }: { kind: "link" | "lite_app" | "mini_program" | "note" | "music" | "ting_listen" | "ting_category" }) {
  switch (kind) {
    case "link":
      return <Link2 size={20} strokeWidth={1.7} />;
    case "lite_app":
    case "mini_program":
      return <Layers size={20} strokeWidth={1.7} />;
    case "note":
      return <FileText size={20} strokeWidth={1.7} />;
    case "music":
      return <Music size={20} strokeWidth={1.7} />;
    case "ting_listen":
    case "ting_category":
      return <Radio size={20} strokeWidth={1.7} />;
  }
}

function compactKindLabel(kind: "link" | "lite_app" | "mini_program" | "note" | "music" | "ting_listen" | "ting_category"): string {
  switch (kind) {
    case "link":
      return t("moments.kindLink");
    case "lite_app":
      return t("moments.kindLiteApp");
    case "mini_program":
      return t("moments.kindMiniProgram");
    case "note":
      return t("moments.kindNote");
    case "music":
      return t("moments.kindMusic");
    case "ting_listen":
    case "ting_category":
      return t("moments.kindAudio");
  }
}

function compactMetaLine(
  kind: "link" | "lite_app" | "mini_program" | "note" | "music" | "ting_listen" | "ting_category",
  share: MomentShare,
  host?: string,
): string {
  switch (kind) {
    case "link":
      return host || share.source || t("moments.kindLink");
    case "lite_app":
      return [t("moments.kindLiteApp"), share.source].filter(Boolean).join(" · ");
    case "mini_program":
      return [t("moments.kindMiniProgram"), share.source].filter(Boolean).join(" · ");
    case "note":
      return [t("moments.kindNote"), share.subtitle || share.source].filter(Boolean).join(" · ");
    case "music":
      return [share.subtitle, share.album, t("moments.kindMusic")].filter(Boolean).join(" · ");
    case "ting_listen":
    case "ting_category":
      return [share.subtitle || share.source, t("moments.kindAudio")].filter(Boolean).join(" · ");
  }
}
