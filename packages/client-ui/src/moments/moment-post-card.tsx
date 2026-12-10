import type { Moment, NativeContact } from "@agent-wechat/shared";
import { AlertCircle, Download, Heart, MapPin, MessageCircle, MoreHorizontal, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import {
  downloadAllMomentMedia,
  momentMediaDownloadVariant,
  momentPostDownloadAction,
  momentPostHasOverflowMenu,
  saveMediaToDisk,
  suggestMediaFilename,
} from "../media-download.ts";
import type { Account } from "../session.ts";
import type { MomentCommentReplyTarget } from "./moment-comment-store.ts";
import { MomentCommentBar, MomentCommentPreview, MomentCommentThread } from "./moment-comments.tsx";
import { MomentDeleteDialog } from "./moment-delete-dialog.tsx";
import { momentErrorMessage } from "./moment-errors.ts";
import {
  formatLikesSummary,
  formatMomentDetailTime,
  formatMomentDuration,
  formatMomentLocation,
  formatMomentTime,
  resolveMomentAuthor,
  shouldCollapseCopy,
} from "./moment-helpers.ts";
import { MomentLightbox, MomentPhotoGrid, MomentVideoPlayer } from "./moment-media.tsx";
import { MomentShareCard } from "./moment-share-card.tsx";

/**
 * Modern media-first Moments post card shared by Feed, Albums, and Post Detail.
 */
export function MomentPostCard({
  connection,
  accountId,
  post,
  contacts,
  account,
  mode = "feed",
  onOpenAlbum,
  onOpenDetail,
  onPostUpdated,
  onReloadPost,
  onPostDeleted,
}: {
  connection: Connection;
  accountId: string;
  post: Moment;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  mode?: "feed" | "detail";
  onOpenAlbum: (username: string) => void;
  onOpenDetail: (postId: string) => void;
  onPostUpdated: (updated: Moment) => void;
  onReloadPost: () => void;
  onPostDeleted?: (postId: string, profileError: string | null) => void;
}) {
  const [expandedCopy, setExpandedCopy] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);
  const [likePending, setLikePending] = useState<boolean | null>(null);
  const [likeError, setLikeError] = useState("");
  const [downloadingMedia, setDownloadingMedia] = useState(false);
  const [downloadError, setDownloadError] = useState("");
  const [replyTarget, setReplyTarget] = useState<MomentCommentReplyTarget | null>(null);
  const replyInputRef = useRef<HTMLInputElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const downloadAbortRef = useRef<AbortController | null>(null);
  const isOwnPost = Boolean(account?.ownUsername) && post.author === account?.ownUsername;
  const downloadAction = momentPostDownloadAction(post);
  const hasOverflowMenu = momentPostHasOverflowMenu(post, mode, isOwnPost);

  useEffect(() => {
    return () => {
      downloadAbortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    if (!menuOpen) return;
    const close = (event: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(event.target as Node)) setMenuOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setMenuOpen(false);
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);

  const authorName = resolveMomentAuthor(post.author, post.authorName, contacts, account);
  const timeText = mode === "detail" ? formatMomentDetailTime(post.createdAt) : formatMomentTime(post.createdAt);
  const locationText = formatMomentLocation(post.location);
  const collapsible = mode === "feed" && shouldCollapseCopy(post.text);

  const displayedLiked = likePending !== null ? likePending : post.likedByMe;
  const displayedLikeCount =
    likePending === null
      ? post.likes.length
      : likePending && !post.likedByMe
        ? post.likes.length + 1
        : !likePending && post.likedByMe
          ? Math.max(0, post.likes.length - 1)
          : post.likes.length;

  async function toggleLike() {
    if (likePending !== null) return;
    const nextLiked = !post.likedByMe;
    setLikePending(nextLiked);
    setLikeError("");
    try {
      const updated = nextLiked
        ? await connection.session.client.likeMoment(accountId, post.id)
        : await connection.session.client.unlikeMoment(accountId, post.id);
      onPostUpdated(updated);
    } catch (error) {
      setLikeError(momentErrorMessage(error));
    } finally {
      setLikePending(null);
    }
  }

  async function handleDownloadMedia() {
    if (downloadingMedia || !downloadAction) return;
    setMenuOpen(false);
    setDownloadError("");
    setDownloadingMedia(true);
    const controller = new AbortController();
    downloadAbortRef.current = controller;
    try {
      if (downloadAction.kind === "all") {
        const result = await downloadAllMomentMedia({
          connection,
          accountId,
          post,
          signal: controller.signal,
        });
        if (!controller.signal.aborted && result.failed.length > 0) {
          const firstError = result.failed[0]?.error;
          setDownloadError(
            result.failed.length === 1
              ? momentErrorMessage(firstError)
              : t("moments.downloadSomeFailed", { failed: result.failed.length, total: post.media.length }),
          );
        }
      } else {
        const item = post.media[0];
        if (!item) return;
        const filename = suggestMediaFilename({
          kind: "moment",
          postId: post.id,
          mediaKind: item.kind,
          position: 0,
          total: 1,
        });
        await saveMediaToDisk({
          connection,
          accountId,
          target: {
            kind: "moment",
            postId: post.id,
            index: item.index,
            variant: momentMediaDownloadVariant(item),
          },
          filename,
          signal: controller.signal,
        });
      }
    } catch (error) {
      if (!controller.signal.aborted) {
        setDownloadError(momentErrorMessage(error));
      }
    } finally {
      if (downloadAbortRef.current === controller) {
        downloadAbortRef.current = null;
      }
      if (!controller.signal.aborted) {
        setDownloadingMedia(false);
      }
    }
  }

  const likesSummary = mode === "feed" ? formatLikesSummary(post.likes, contacts, account) : "";
  const rightMeta =
    likesSummary ||
    (post.kind === "images" && post.media.length > 1
      ? t("moments.photoCount", { count: post.media.length })
      : post.kind === "video" && post.media[0]?.durationSeconds
        ? formatMomentDuration(post.media[0].durationSeconds)
        : "");

  return (
    <article className={`moments-card${mode === "detail" ? " is-detail" : ""}`} data-moment-id={post.id}>
      <header className="moments-card-head">
        <button
          type="button"
          className="moments-author-avatar"
          aria-label={t("moments.openAlbumFor", { name: authorName })}
          onClick={() => onOpenAlbum(post.author)}
        >
          <HubAvatar connection={connection} account={accountId} username={post.author} name={authorName} />
        </button>
        <div className="moments-author-meta">
          <button type="button" className="moments-author-name" onClick={() => onOpenAlbum(post.author)}>
            {emojiText(authorName)}
          </button>
          <div className="moments-post-meta">
            {timeText && <time>{timeText}</time>}
            {timeText && locationText && <span aria-hidden="true">·</span>}
            {locationText && (
              <span className="moments-location">
                <MapPin size={11} strokeWidth={1.9} aria-hidden="true" />
                {emojiText(locationText)}
              </span>
            )}
          </div>
        </div>
        {hasOverflowMenu && (
          <div ref={menuRef} className="moments-card-menu-wrap">
            <button
              type="button"
              className="moments-more-btn"
              aria-label={t("moments.postActions")}
              aria-expanded={menuOpen}
              aria-haspopup="menu"
              aria-busy={downloadingMedia || undefined}
              onClick={() => setMenuOpen((open) => !open)}
            >
              {downloadingMedia ? <span className="media-spinner" aria-hidden="true" /> : <MoreHorizontal size={18} strokeWidth={1.8} />}
            </button>
            {menuOpen && (
              <div className="moments-card-menu" role="menu">
                {mode === "feed" && (
                  <button
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setMenuOpen(false);
                      onOpenDetail(post.id);
                    }}
                  >
                    {t("moments.viewPost")}
                  </button>
                )}
                {downloadAction && (
                  <button type="button" role="menuitem" disabled={downloadingMedia} onClick={() => void handleDownloadMedia()}>
                    <Download size={14} strokeWidth={1.8} aria-hidden="true" />
                    <span>
                      {downloadAction.kind === "all"
                        ? t("moments.downloadAll")
                        : downloadAction.mediaKind === "video"
                          ? t("moments.downloadVideo")
                          : t("moments.downloadPhoto")}
                    </span>
                  </button>
                )}
                {isOwnPost && (
                  <button
                    type="button"
                    role="menuitem"
                    className="is-danger"
                    onClick={() => {
                      setMenuOpen(false);
                      setConfirmDelete(true);
                    }}
                  >
                    <Trash2 size={14} strokeWidth={1.8} aria-hidden="true" />
                    <span>{t("moments.delete")}</span>
                  </button>
                )}
              </div>
            )}
          </div>
        )}
      </header>

      {post.text.trim() && (
        <div className="moments-copy-wrap">
          <p className={`moments-copy${collapsible && !expandedCopy ? " is-clamped" : ""}`}>{emojiText(post.text)}</p>
          {collapsible && (
            <button type="button" className="moments-copy-toggle" onClick={() => setExpandedCopy((open) => !open)}>
              {expandedCopy ? t("moments.showLess") : t("moments.showMore")}
            </button>
          )}
        </div>
      )}

      {post.kind === "images" && (
        <MomentPhotoGrid
          connection={connection}
          account={accountId}
          postId={post.id}
          media={post.media}
          detail={mode === "detail"}
          onOpenLightbox={(idx) => setLightboxIndex(idx)}
        />
      )}

      {post.kind === "video" && post.media[0] && (
        <MomentVideoPlayer connection={connection} account={accountId} postId={post.id} item={post.media[0]} onOpenLightbox={() => setLightboxIndex(0)} />
      )}

      {post.kind !== "text" && post.kind !== "images" && post.kind !== "video" && (
        <div className="moments-share-wrap">
          <MomentShareCard connection={connection} account={accountId} post={post} onOpenLightbox={(idx) => setLightboxIndex(idx)} />
        </div>
      )}

      <div className="moments-engage-row">
        <div className="moments-engage-actions">
          <button
            type="button"
            className={`moments-pill-btn${displayedLiked ? " is-liked" : ""}`}
            aria-pressed={displayedLiked}
            aria-label={displayedLiked ? t("moments.unlike") : t("moments.like")}
            disabled={likePending !== null}
            onClick={() => void toggleLike()}
          >
            <Heart size={15} strokeWidth={1.8} fill={displayedLiked ? "currentColor" : "none"} aria-hidden="true" />
            {displayedLikeCount > 0 && <span>{displayedLikeCount}</span>}
          </button>
          <button
            type="button"
            className="moments-pill-btn"
            aria-label={t("moments.comment")}
            onClick={() => {
              if (mode === "feed") {
                onOpenDetail(post.id);
              } else {
                replyInputRef.current?.focus();
              }
            }}
          >
            <MessageCircle size={15} strokeWidth={1.8} aria-hidden="true" />
            {post.comments.length > 0 && <span>{post.comments.length}</span>}
          </button>
        </div>
        {rightMeta && <span className="moments-engage-summary">{emojiText(rightMeta)}</span>}
      </div>

      {(likeError || downloadError) && (
        <div className="moments-card-error" role="alert">
          <AlertCircle size={14} aria-hidden="true" />
          <span>{downloadError || likeError}</span>
        </div>
      )}

      {mode === "detail" && post.likes.length > 0 && (
        <section className="moments-detail-likes" aria-label={t("moments.likesHeading")}>
          <Heart size={13} strokeWidth={1.9} className="moments-detail-likes-icon" aria-hidden="true" />
          <div className="moments-detail-likes-list">
            {post.likes.map((like, idx) => {
              const name = resolveMomentAuthor(like.user, like.name, contacts, account);
              return (
                <span key={`${like.user}:${String(like.at)}`} className="moments-detail-like-item">
                  {idx > 0 && <span className="moments-detail-like-sep">, </span>}
                  <button type="button" className="moments-inline-author" onClick={() => onOpenAlbum(like.user)}>
                    {emojiText(name)}
                  </button>
                </span>
              );
            })}
          </div>
        </section>
      )}

      {mode === "feed" ? (
        <MomentCommentPreview
          comments={post.comments}
          contacts={contacts}
          account={account}
          onOpenAlbum={onOpenAlbum}
          onOpenDetail={() => onOpenDetail(post.id)}
        />
      ) : (
        <>
          <MomentCommentThread
            connection={connection}
            accountId={accountId}
            post={post}
            contacts={contacts}
            account={account}
            onOpenAlbum={onOpenAlbum}
            onReply={(target) => {
              setReplyTarget(target);
              replyInputRef.current?.focus();
            }}
            onPostUpdated={onPostUpdated}
          />
          <MomentCommentBar
            connection={connection}
            accountId={accountId}
            post={post}
            account={account}
            authorName={authorName}
            replyTarget={replyTarget}
            inputRef={replyInputRef}
            onClearReply={() => setReplyTarget(null)}
            onReloadPost={onReloadPost}
          />
        </>
      )}

      <MomentLightbox
        connection={connection}
        account={accountId}
        post={post}
        authorName={authorName}
        index={lightboxIndex}
        onSelect={setLightboxIndex}
        onClose={() => setLightboxIndex(null)}
      />

      {confirmDelete && isOwnPost && (
        <MomentDeleteDialog
          connection={connection}
          accountId={accountId}
          postId={post.id}
          onDeleted={(outcome) => onPostDeleted?.(outcome.id, outcome.profileError)}
          onClose={() => setConfirmDelete(false)}
        />
      )}
    </article>
  );
}
