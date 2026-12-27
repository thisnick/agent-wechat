import type { Moment, MomentComment, NativeContact } from "@agent-wechat/shared";
import { AlertCircle, Trash2, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import type { Account } from "../session.ts";
import { CloseButton } from "../ui.tsx";
import { MomentCommentController, type MomentCommentReplyTarget } from "./moment-comment-store.ts";
import { momentErrorMessage } from "./moment-errors.ts";
import { formatMomentTime, resolveMomentAuthor, resolveReplyTarget } from "./moment-helpers.ts";

/** Renders up to two comments plus a "View all N comments" link on feed cards. */
export function MomentCommentPreview({
  comments,
  contacts,
  account,
  onOpenAlbum,
  onOpenDetail,
}: {
  comments: readonly MomentComment[];
  contacts: readonly NativeContact[];
  account: Account | undefined;
  onOpenAlbum: (username: string) => void;
  onOpenDetail: () => void;
}) {
  if (comments.length === 0) return null;
  const shown = comments.slice(0, 2);
  return (
    <div className="moments-comment-preview">
      {shown.map((comment) => {
        const author = resolveMomentAuthor(comment.user, comment.name, contacts, account);
        const replyUser = comment.replyTo?.user;
        const replyTarget = replyUser ? resolveReplyTarget(replyUser, comments, contacts, account) : null;
        return (
          <div key={comment.id} className="moments-comment-preview-row">
            <div className="moments-comment-preview-body">
              <button type="button" className="moments-inline-author" onClick={() => onOpenAlbum(comment.user)}>
                {emojiText(author)}
              </button>
              {replyUser && replyTarget && (
                <span className="moments-reply-to">
                  {" "}
                  {t("moments.repliedTo")}{" "}
                  <button type="button" className="moments-inline-author is-muted" onClick={() => onOpenAlbum(replyUser)}>
                    {emojiText(replyTarget)}
                  </button>
                </span>
              )}
              {comment.text && <span className="moments-comment-text"> {emojiText(comment.text)}</span>}
              <CommentMediaChips comment={comment} />
            </div>
            <time className="moments-comment-time">{formatMomentTime(comment.at)}</time>
          </div>
        );
      })}
      {comments.length > 2 && (
        <button type="button" className="moments-view-all-comments" onClick={onOpenDetail}>
          {t("moments.viewAllComments", { count: comments.length })}
        </button>
      )}
    </div>
  );
}

/** Full threaded comment list for Post Detail, with reply and own-comment delete. */
export function MomentCommentThread({
  connection,
  accountId,
  post,
  contacts,
  account,
  onOpenAlbum,
  onReply,
  onPostUpdated,
}: {
  connection: Connection;
  accountId: string;
  post: Moment;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  onOpenAlbum: (username: string) => void;
  onReply: (target: MomentCommentReplyTarget) => void;
  onPostUpdated: (updated: Moment) => void;
}) {
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [deleteError, setDeleteError] = useState("");
  const ownUsername = account?.ownUsername ?? "";

  async function confirmDelete(commentId: string) {
    if (deletingId) return;
    setDeletingId(commentId);
    setDeleteError("");
    try {
      const updated = await connection.session.client.deleteMomentComment(accountId, post.id, commentId);
      setConfirmDeleteId(null);
      onPostUpdated(updated);
    } catch (error) {
      setDeleteError(momentErrorMessage(error));
    } finally {
      setDeletingId(null);
    }
  }

  return (
    <section className="moments-thread" aria-label={t("moments.commentsHeading")}>
      {deleteError && (
        <div className="moments-inline-error" role="alert">
          <AlertCircle size={14} aria-hidden="true" />
          <span>{deleteError}</span>
        </div>
      )}
      {post.comments.length === 0 ? (
        <p className="moments-no-comments">{t("moments.noCommentsYet")}</p>
      ) : (
        post.comments.map((comment) => {
          const author = resolveMomentAuthor(comment.user, comment.name, contacts, account);
          const replyUser = comment.replyTo?.user;
          const replyTarget = replyUser ? resolveReplyTarget(replyUser, post.comments, contacts, account) : null;
          const isOwn = Boolean(ownUsername) && comment.user === ownUsername;
          const confirming = confirmDeleteId === comment.id;
          return (
            <div key={comment.id} className={`moments-thread-item${comment.replyTo ? " is-reply" : ""}`}>
              <button
                type="button"
                className="moments-thread-avatar"
                aria-label={t("moments.openAlbumFor", { name: author })}
                onClick={() => onOpenAlbum(comment.user)}
              >
                <HubAvatar connection={connection} account={accountId} username={comment.user} name={author} />
              </button>
              <div className="moments-thread-content">
                <div className="moments-thread-meta">
                  <button type="button" className="moments-inline-author" onClick={() => onOpenAlbum(comment.user)}>
                    {emojiText(author)}
                  </button>
                  {replyUser && replyTarget && (
                    <span className="moments-reply-to">
                      {t("moments.repliedTo")}{" "}
                      <button type="button" className="moments-inline-author is-muted" onClick={() => onOpenAlbum(replyUser)}>
                        {emojiText(replyTarget)}
                      </button>
                    </span>
                  )}
                  <time className="moments-comment-time">{formatMomentTime(comment.at)}</time>
                </div>
                <p className="moments-thread-text">
                  {comment.text && <span>{emojiText(comment.text)}</span>}
                  <CommentMediaChips comment={comment} />
                </p>
                {confirming ? (
                  <div className="moments-delete-confirm">
                    <span>{t("moments.deleteCommentConfirm")}</span>
                    <button type="button" className="moments-confirm-cancel" disabled={deletingId === comment.id} onClick={() => setConfirmDeleteId(null)}>
                      {t("moments.cancel")}
                    </button>
                    <button
                      type="button"
                      className="moments-confirm-danger"
                      disabled={deletingId === comment.id}
                      onClick={() => void confirmDelete(comment.id)}
                    >
                      {deletingId === comment.id ? t("moments.deleting") : t("moments.delete")}
                    </button>
                  </div>
                ) : (
                  <div className="moments-thread-actions">
                    <button type="button" className="moments-text-action" onClick={() => onReply({ id: comment.id, user: comment.user, name: author })}>
                      {t("moments.reply")}
                    </button>
                    {isOwn && (
                      <button
                        type="button"
                        className="moments-text-action is-danger"
                        aria-label={t("moments.deleteCommentLabel")}
                        onClick={() => {
                          setDeleteError("");
                          setConfirmDeleteId(comment.id);
                        }}
                      >
                        <Trash2 size={12} aria-hidden="true" />
                        {t("moments.delete")}
                      </button>
                    )}
                  </div>
                )}
              </div>
            </div>
          );
        })
      )}
    </section>
  );
}

/** Bottom pill reply bar with persisted `Idempotency-Key` receipt and `needs_review` recovery. */
export function MomentCommentBar({
  connection,
  accountId,
  post,
  account,
  authorName,
  replyTarget,
  inputRef,
  onClearReply,
  onReloadPost,
}: {
  connection: Connection;
  accountId: string;
  post: Moment;
  account: Account | undefined;
  authorName: string;
  replyTarget: MomentCommentReplyTarget | null;
  inputRef: RefObject<HTMLInputElement | null>;
  onClearReply: () => void;
  onReloadPost: () => void;
}) {
  const [text, setText] = useState("");
  const composing = useRef(false);
  const reloadRef = useRef(onReloadPost);
  reloadRef.current = onReloadPost;

  const controller = useMemo(
    () =>
      new MomentCommentController({
        client: connection.session.client,
        storage: connection.cache,
        onEvent: connection.session.onEvent,
        account: accountId,
        postId: post.id,
        autoStart: false,
        onSettled: () => reloadRef.current(),
      }),
    [connection, accountId, post.id],
  );

  useEffect(() => {
    controller.start();
    return () => controller.stop();
  }, [controller]);
  const state = useSyncExternalStore(controller.subscribe, controller.snapshot);
  const needsRecovery = state.receipt?.state === "needs_review" || state.receipt?.state === "uncertain";

  async function handleSubmit() {
    const draft = text.trim();
    if (!draft || state.busy || needsRecovery) return;
    const currentReply = replyTarget ?? undefined;
    setText("");
    onClearReply();
    const outcome = await controller.submit(draft, currentReply);
    if (outcome.restoreDraft) setText(draft);
  }

  const placeholder = replyTarget ? t("moments.replyToPlaceholder", { name: replyTarget.name }) : t("moments.commentPlaceholder", { name: authorName });
  const ownName = account?.alias || accountId;

  return (
    <div className="moments-composer-area">
      {needsRecovery && state.receipt && (
        <div className="moments-recovery-banner" role="status">
          <AlertCircle size={16} strokeWidth={1.8} aria-hidden="true" />
          <div className="moments-recovery-copy">
            <strong>{t("moments.commentNeedsReviewTitle")}</strong>
            <span>{state.receipt.error || t("moments.commentNeedsReviewDetail")}</span>
          </div>
          <div className="moments-recovery-actions">
            <button type="button" className="moments-btn-secondary" disabled={state.busy} onClick={() => controller.dismiss()}>
              {t("moments.dismiss")}
            </button>
            <button type="button" className="moments-btn-primary" disabled={state.busy} onClick={() => void controller.checkStatus()}>
              {state.busy ? t("moments.checkingStatus") : t("moments.checkStatus")}
            </button>
          </div>
        </div>
      )}

      {!needsRecovery && state.error && (
        <div className="moments-inline-error" role="alert">
          <AlertCircle size={14} aria-hidden="true" />
          <span>{state.error}</span>
          <CloseButton size="sm" className="moments-inline-error-close" label={t("moments.dismiss")} title={false} onClick={() => controller.clearError()} />
        </div>
      )}

      {replyTarget && (
        <div className="moments-reply-chip">
          <span>{t("moments.replyingTo", { name: replyTarget.name })}</span>
          <button type="button" aria-label={t("moments.cancelReply")} onClick={onClearReply}>
            <X size={13} aria-hidden="true" />
          </button>
        </div>
      )}

      <form
        className="moments-reply-bar"
        onSubmit={(event) => {
          event.preventDefault();
          void handleSubmit();
        }}
      >
        <span className="moments-reply-avatar" aria-hidden="true">
          <HubAvatar connection={connection} account={accountId} username={account?.ownUsername} name={ownName} />
        </span>
        <input
          ref={inputRef}
          type="text"
          className="moments-reply-input"
          value={text}
          placeholder={placeholder}
          aria-label={placeholder}
          disabled={state.busy || needsRecovery}
          onCompositionStart={() => {
            composing.current = true;
          }}
          onCompositionEnd={() => {
            composing.current = false;
          }}
          onChange={(event) => {
            setText(event.target.value);
            if (state.error) controller.clearError();
          }}
          onKeyDown={(event) => {
            if (event.key === "Escape" && replyTarget) {
              event.preventDefault();
              onClearReply();
            }
            if (event.key === "Enter" && composing.current) {
              event.preventDefault();
            }
          }}
        />
        <button type="submit" className="moments-send-btn" disabled={state.busy || needsRecovery || !text.trim()}>
          {state.busy ? t("moments.sending") : t("moments.send")}
        </button>
      </form>
    </div>
  );
}

function CommentMediaChips({ comment }: { comment: MomentComment }) {
  if (comment.imageCount <= 0 && comment.stickers.length === 0) return null;
  return (
    <span className="moments-comment-chips">
      {comment.imageCount > 0 && (
        <span className="moments-comment-chip">{comment.imageCount > 1 ? `${t("moments.photoTag")} ×${comment.imageCount}` : t("moments.photoTag")}</span>
      )}
      {comment.stickers.length > 0 && (
        <span className="moments-comment-chip">
          {comment.stickers.length > 1 ? `${t("moments.stickerTag")} ×${comment.stickers.length}` : t("moments.stickerTag")}
        </span>
      )}
    </span>
  );
}
