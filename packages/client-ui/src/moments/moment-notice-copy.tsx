import type { MomentNotice, MomentNoticeKind, NativeContact } from "@agent-wechat/shared";
import { AtSign, Bell, Heart, MessageCircle } from "lucide-react";
import type { ReactNode } from "react";
import { emojiText } from "../emoji-text.ts";
import { richText } from "../i18n.ts";
import type { Account } from "../session.ts";
import { resolveMomentAuthor } from "./moment-helpers.ts";

/** Renders concise, translator-friendly sentence copy for every `MomentNoticeKind`. */
export function renderNoticeCopy(notice: MomentNotice, contacts: readonly NativeContact[], account: Account | undefined): ReactNode[] {
  const actorName = resolveMomentAuthor(notice.from, notice.fromName, contacts, account);
  const name = <strong className="moments-notice-actor">{emojiText(actorName)}</strong>;

  switch (notice.kind) {
    case "like":
      return richText(notice.relatedToMe ? "moments.noticeLiked" : "moments.noticeLikedPost", { name });
    case "comment":
      return richText(notice.relatedToMe ? "moments.noticeCommented" : "moments.noticeCommentedPost", { name });
    case "reply": {
      const replyUser = notice.replyTo?.user;
      if (replyUser) {
        if (account?.ownUsername && replyUser === account.ownUsername) {
          return richText("moments.noticeRepliedYou", { name });
        }
        const targetName = resolveMomentAuthor(replyUser, null, contacts, account);
        return richText("moments.noticeRepliedTo", {
          name,
          target: <span className="moments-notice-target">{emojiText(targetName)}</span>,
        });
      }
      return richText("moments.noticeReplied", { name });
    }
    case "mention":
      return richText("moments.noticeMentioned", { name });
    case "other":
      return richText("moments.noticeOther", { name });
  }
}

/** Small semantic icon representing each `MomentNoticeKind`. */
export function NoticeKindIcon({ kind, size = 12 }: { kind: MomentNoticeKind; size?: number }) {
  switch (kind) {
    case "like":
      return <Heart size={size} strokeWidth={1.9} className="moments-notice-kind-icon is-like" aria-hidden="true" />;
    case "comment":
    case "reply":
      return <MessageCircle size={size} strokeWidth={1.9} className="moments-notice-kind-icon" aria-hidden="true" />;
    case "mention":
      return <AtSign size={size} strokeWidth={1.9} className="moments-notice-kind-icon is-mention" aria-hidden="true" />;
    case "other":
      return <Bell size={size} strokeWidth={1.9} className="moments-notice-kind-icon" aria-hidden="true" />;
  }
}
