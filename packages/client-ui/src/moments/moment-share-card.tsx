import type { Moment, MomentKind, MomentShare } from "@agent-wechat/shared";
import { ArrowUpRight, ChevronRight, FileText, Film, Layers, Link2, Music, Newspaper, Play, Radio } from "lucide-react";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { safeMomentShareTarget } from "./moment-helpers.ts";
import { MomentMediaTile } from "./moment-media.tsx";

type ShareCardKind = Exclude<MomentKind, "text" | "images" | "video">;

/**
 * Renders every non-photo/non-video `MomentKind` without badge clutter:
 * - `article`, `channels`: editorial cover card
 * - `channels_live`: cover + subtle live dot + "Open on phone"
 * - `link`, `lite_app`, `mini_program`, `note`, `music`, `ting_listen`, `ting_category`: compact horizontal card
 * - `other`: quiet unsupported row
 */
export function MomentShareCard({ connection, account, post }: { connection: Connection; account: string; post: Moment }) {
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
    case "channels":
      return <EditorialShareCard connection={connection} account={account} post={post} share={post.share} kind={kind} />;
    case "channels_live":
      return <ChannelsLiveCard connection={connection} account={account} post={post} share={post.share} />;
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

function EditorialShareCard({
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
  kind: "article" | "channels";
}) {
  const target = kind === "article" ? safeMomentShareTarget(share.url) : null;
  const coverMedia = post.media[0];
  const sourceLine =
    kind === "article"
      ? [share.source, t("moments.kindArticle")].filter(Boolean).join(" · ")
      : [t("moments.kindChannels"), share.source].filter(Boolean).join(" · ");
  const title = share.title.trim() || target?.host || (kind === "article" ? t("moments.kindArticle") : t("moments.kindChannels"));

  const body = (
    <>
      {coverMedia && (
        <div className="moments-editorial-cover">
          <MomentMediaTile connection={connection} account={account} postId={post.id} index={coverMedia.index} variant="thumb" alt="" />
          {kind === "channels" && (
            <span className="moments-editorial-play" aria-hidden="true">
              <Play size={18} fill="currentColor" strokeWidth={1.5} />
            </span>
          )}
        </div>
      )}
      <div className="moments-editorial-body">
        <span className="moments-editorial-source">
          {kind === "article" ? <Newspaper size={13} strokeWidth={1.7} aria-hidden="true" /> : <Film size={13} strokeWidth={1.7} aria-hidden="true" />}
          <span>{emojiText(sourceLine)}</span>
          {target && <ArrowUpRight size={14} strokeWidth={1.7} className="moments-share-arrow" aria-hidden="true" />}
        </span>
        <strong className="moments-editorial-title">{emojiText(title)}</strong>
      </div>
    </>
  );

  if (target) {
    return (
      <a className="moments-editorial-card is-link" href={target.href} target="_blank" rel="noopener noreferrer">
        {body}
      </a>
    );
  }
  return <div className="moments-editorial-card">{body}</div>;
}

function ChannelsLiveCard({ connection, account, post, share }: { connection: Connection; account: string; post: Moment; share: MomentShare }) {
  const coverMedia = post.media[0];
  const title = share.title.trim() || share.source?.trim() || t("moments.kindChannelsLive");
  return (
    <div className="moments-compact-card moments-live-card">
      <div className="moments-compact-art moments-live-art" aria-hidden="true">
        {coverMedia ? (
          <MomentMediaTile connection={connection} account={account} postId={post.id} index={coverMedia.index} variant="thumb" alt="" />
        ) : (
          <Radio size={20} strokeWidth={1.7} />
        )}
      </div>
      <div className="moments-compact-copy">
        <span className="moments-live-meta">
          <i className="moments-live-dot" aria-hidden="true" />
          <span>{[t("moments.liveBadge"), share.source || t("moments.kindChannels")].filter(Boolean).join(" · ")}</span>
        </span>
        <strong>{emojiText(title)}</strong>
      </div>
      <span className="moments-open-on-phone">{t("moments.openOnPhone")}</span>
    </div>
  );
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
  const target = safeMomentShareTarget(share.url);
  const coverMedia = post.media[0];
  const title = share.title.trim() || target?.host || compactKindLabel(kind);
  const metaLine = compactMetaLine(kind, share, target?.host);
  const isAudio = kind === "music" || kind === "ting_listen" || kind === "ting_category";

  const content = (
    <>
      <div className={`moments-compact-art${isAudio ? " is-audio" : ""}`} aria-hidden="true">
        {coverMedia ? (
          <MomentMediaTile connection={connection} account={account} postId={post.id} index={coverMedia.index} variant="thumb" alt="" />
        ) : (
          <CompactKindIcon kind={kind} />
        )}
      </div>
      <div className="moments-compact-copy">
        <strong>{emojiText(title)}</strong>
        {metaLine && <span className="moments-compact-meta">{emojiText(metaLine)}</span>}
      </div>
      <span className="moments-compact-trail" aria-hidden="true">
        {target ? <ArrowUpRight size={15} strokeWidth={1.7} /> : isAudio ? <Play size={14} strokeWidth={1.8} /> : <ChevronRight size={15} strokeWidth={1.7} />}
      </span>
    </>
  );

  if (target) {
    return (
      <a className="moments-compact-card is-link" href={target.href} target="_blank" rel="noopener noreferrer">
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
