import { useEffect, useState } from "react";
import {
  ArrowLeftRight,
  Building2,
  ChevronRight,
  FileText,
  FileUp,
  Gift,
  Grid2x2,
  MapPin,
  Megaphone,
  Phone,
  Radio,
  Receipt,
  UserRound,
  Video,
} from "lucide-react";
import type { MessageSummary } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { cardAvatarCacheFor } from "./card-avatar-cache.ts";
import { HubAvatar } from "./avatars.tsx";
import { Avatar } from "./ui.tsx";
import { t } from "./i18n.ts";
import { emojiText } from "./emoji-text.ts";
import {
  contactCardSubline,
  type ContactCardSummary,
} from "./contact-card-helpers.ts";
import {
  callOutcomeText,
  contactCardLabel,
  redPacketStatusText,
  splitBillInvolvementText,
  transferStatusBadge,
  transferStatusText,
} from "./message-summary-text.ts";
import "./message-summary.css";

const MISSED_CALL_OUTCOMES = new Set([
  "not_connected",
  "canceled",
  "canceled_by_peer",
  "declined",
  "declined_by_peer",
  "busy",
  "busy_peer",
  "not_answered",
  "not_answered_by_peer",
]);

export function useMessageCardAvatar(
  connection: Connection | undefined,
  account: string | undefined,
  messageId: string | undefined,
  enabled: boolean,
): string {
  const client = connection?.session.client;
  const [url, setUrl] = useState<string>(() =>
    enabled && client && account && messageId
      ? cardAvatarCacheFor(client).peek(account, messageId)
      : "",
  );

  useEffect(() => {
    if (!enabled || !client || !account || !messageId) {
      setUrl("");
      return;
    }
    return cardAvatarCacheFor(client).acquire(account, messageId, setUrl);
  }, [enabled, client, account, messageId]);

  return url;
}

export function MessageCardAvatar({
  connection,
  account,
  messageId,
  contactId,
  avatarAvailable,
  cardKind,
  name,
}: {
  connection?: Connection;
  account?: string;
  messageId?: string;
  contactId?: string | null;
  avatarAvailable?: boolean | null;
  cardKind: ContactCardSummary["cardKind"];
  name: string;
}) {
  const proxyUrl = useMessageCardAvatar(
    connection,
    account,
    messageId,
    !!connection && !!account && !!messageId && !contactId && avatarAvailable === true,
  );

  if (connection && account && contactId) {
    return (
      <span className="summary-contact-avatar" aria-hidden="true">
        <HubAvatar
          connection={connection}
          account={account}
          username={contactId}
          name={name}
        />
      </span>
    );
  }
  if (proxyUrl) {
    return (
      <span className="summary-contact-avatar" aria-hidden="true">
        <Avatar name={name} src={proxyUrl} />
      </span>
    );
  }
  const Icon =
    cardKind === "wecom" || cardKind === "customer_support"
      ? Building2
      : UserRound;
  return (
    <span className="summary-card-icon" aria-hidden="true">
      <Icon size={18} />
    </span>
  );
}

/**
 * Uniform contact-card surface reused across chat bubbles, staged composer drafts,
 * and the Share card destination confirmation modal.
 */
export function ContactCardSurface({
  summary,
  connection,
  account,
  messageId,
  onClick,
  className = "",
}: {
  summary: ContactCardSummary;
  connection?: Connection;
  account?: string;
  messageId?: string;
  onClick?: () => void;
  className?: string;
}) {
  const displayName =
    summary.nickname?.trim() ||
    (summary.username?.trim() && !summary.username.trim().endsWith("@stranger")
      ? summary.username.trim()
      : undefined) ||
    contactCardLabel(summary.cardKind);
  const subline = contactCardSubline(summary);
  const interactive = !!onClick;
  const content = (
    <>
      <div className="summary-card-body">
        <MessageCardAvatar
          connection={connection}
          account={account}
          messageId={messageId}
          contactId={summary.contactId}
          avatarAvailable={summary.avatarAvailable}
          cardKind={summary.cardKind}
          name={displayName}
        />
        <div className="summary-card-copy">
          <span className="summary-card-title">
            <span>{emojiText(displayName)}</span>
            {summary.verified && (
              <span className="summary-badge is-verified">
                {t("messageSummary.verified")}
              </span>
            )}
            {summary.organization?.trim() && (
              <span className="summary-badge is-org">
                {emojiText(summary.organization.trim())}
              </span>
            )}
          </span>
          {subline && <span className="summary-card-sub">{emojiText(subline)}</span>}
        </div>
      </div>
      <div className="summary-card-foot">
        <span>{contactCardLabel(summary.cardKind)}</span>
        {interactive && (
          <ChevronRight
            size={13}
            className="summary-card-chevron"
            aria-hidden="true"
          />
        )}
      </div>
    </>
  );

  if (onClick) {
    return (
      <button
        type="button"
        className={`bubble summary-card summary-contact-card is-interactive${className ? ` ${className}` : ""}`}
        aria-label={t("contactCards.openDetails", { name: displayName })}
        onClick={onClick}
      >
        {content}
      </button>
    );
  }
  return (
    <div
      className={`bubble summary-card summary-contact-card${className ? ` ${className}` : ""}`}
    >
      {content}
    </div>
  );
}

export function MessageSummaryCard({
  summary,
  direction,
  connection,
  account,
  messageId,
  onOpenContactCard,
}: {
  summary: MessageSummary;
  direction?: string | null;
  connection?: Connection;
  account?: string;
  messageId?: string;
  onOpenContactCard?: (messageId: string, summary: ContactCardSummary) => void;
}) {
  switch (summary.kind) {
    case "contact_card": {
      return (
        <ContactCardSurface
          summary={summary}
          connection={connection}
          account={account}
          messageId={messageId}
          onClick={
            messageId && onOpenContactCard
              ? () => onOpenContactCard(messageId, summary)
              : undefined
          }
        />
      );
    }

    case "call": {
      const missed =
        summary.outcome != null && MISSED_CALL_OUTCOMES.has(summary.outcome);
      const Icon = summary.media === "video" ? Video : Phone;
      return (
        <div className={`bubble summary-call${missed ? " is-missed" : ""}`}>
          <span className="summary-call-icon" aria-hidden="true">
            <Icon size={16} />
          </span>
          <span>{emojiText(callOutcomeText(summary))}</span>
        </div>
      );
    }

    case "transfer": {
      const settled =
        summary.status === "accepted" ||
        summary.status === "accepted_delayed" ||
        summary.status === "rejected" ||
        summary.status === "expired";
      const pending =
        summary.status === "pending" || summary.status === "pending_delayed";
      const badgeClass = pending
        ? "summary-badge is-pending"
        : summary.status === "accepted" || summary.status === "accepted_delayed"
        ? "summary-badge is-settled"
        : "summary-badge";
      return (
        <div className={`bubble summary-card summary-transfer${settled ? " is-settled" : ""}`}>
          <div className="summary-card-body">
            <span className="summary-card-icon" aria-hidden="true">
              <ArrowLeftRight size={17} />
            </span>
            <div className="summary-card-copy">
              {summary.amountText?.trim() && (
                <span className="summary-card-amount">{summary.amountText.trim()}</span>
              )}
              {summary.memo?.trim() && (
                <span className="summary-card-memo">{emojiText(summary.memo.trim())}</span>
              )}
              <span className="summary-card-sub">
                {transferStatusText(summary.status, direction)}
              </span>
            </div>
          </div>
          <div className="summary-card-foot">
            <span>{t("messageSummary.wechatTransfer")}</span>
            <span className={badgeClass}>{transferStatusBadge(summary.status)}</span>
          </div>
        </div>
      );
    }

    case "red_packet": {
      const settled =
        summary.status === "opened" ||
        summary.status === "all_opened" ||
        summary.status === "expired";
      return (
        <div className={`bubble summary-card summary-redpacket${settled ? " is-settled" : ""}`}>
          <div className="summary-card-body">
            <span className="summary-card-icon" aria-hidden="true">
              <Gift size={18} />
            </span>
            <div className="summary-card-copy">
              <span className="summary-card-title">
                {emojiText(summary.greeting?.trim() || t("messageSummary.redPacket"))}
              </span>
              <span className="summary-card-sub">
                {redPacketStatusText(summary.status)}
              </span>
            </div>
          </div>
          <div className="summary-card-foot">
            <span>{t("messageSummary.redPacket")}</span>
            <span className="summary-badge is-redpacket">
              {summary.status === "expired"
                ? t("messageSummary.statusExpired")
                : t("messageSummary.statusReadOnly")}
            </span>
          </div>
        </div>
      );
    }

    case "split_bill":
      return (
        <div className="bubble summary-card summary-transfer is-settled">
          <div className="summary-card-body">
            <span className="summary-card-icon" aria-hidden="true">
              <Receipt size={17} />
            </span>
            <div className="summary-card-copy">
              <span className="summary-card-title">
                {emojiText(summary.title?.trim() || t("messageSummary.splitBill"))}
              </span>
              <span className="summary-card-sub">
                {splitBillInvolvementText(summary.involvement)}
              </span>
            </div>
          </div>
          <div className="summary-card-foot">
            <span>{t("messageSummary.splitBill")}</span>
            <span className="summary-badge">{t("messageSummary.viewOnPhone")}</span>
          </div>
        </div>
      );

    case "mini_program": {
      const appName = summary.appName?.trim();
      const title = summary.title?.trim();
      return (
        <div className="bubble summary-card summary-miniprogram">
          <div className="summary-card-stack">
            {appName && title && (
              <div className="summary-card-head">
                <Grid2x2 size={13} aria-hidden="true" />
                <span>{emojiText(appName)}</span>
              </div>
            )}
            <span className="summary-card-title">
              {emojiText(title || appName || t("messageSummary.miniProgram"))}
            </span>
            {summary.description?.trim() && (
              <span className="summary-card-sub">
                {emojiText(summary.description.trim())}
              </span>
            )}
          </div>
          <div className="summary-card-foot">
            <span>
              {summary.isProfileCard
                ? t("messageSummary.miniProgramCard")
                : t("messageSummary.miniProgram")}
            </span>
            <span>{t("messageSummary.statusReadOnly")}</span>
          </div>
        </div>
      );
    }

    case "note":
      return (
        <div className="bubble summary-card summary-note">
          <div className="summary-card-stack">
            <span className="summary-card-title">
              {emojiText(summary.title?.trim() || t("messageSummary.note"))}
            </span>
            {summary.excerpt?.trim() && (
              <span className="summary-card-sub">
                {emojiText(summary.excerpt.trim())}
              </span>
            )}
          </div>
          <div className="summary-card-foot">
            <span className="summary-card-head">
              <FileText size={12} aria-hidden="true" />
              {t("messageSummary.note")}
            </span>
          </div>
        </div>
      );

    case "channels_live":
      return (
        <div className="bubble summary-card summary-channels-live">
          <div className="summary-card-stack">
            {summary.hostName?.trim() && (
              <div className="summary-card-head">
                {summary.liveStatus !== "ended" && (
                  <span className="summary-live-dot" aria-hidden="true" />
                )}
                <span>{emojiText(summary.hostName.trim())}</span>
              </div>
            )}
            <span className="summary-card-title">
              {emojiText(summary.title?.trim() || t("messageSummary.channelsLive"))}
            </span>
          </div>
          <div className="summary-card-foot">
            <span className="summary-card-head">
              <Radio size={12} aria-hidden="true" />
              {t("messageSummary.channelsLive")}
            </span>
            <span>{t("messageSummary.viewInWechat")}</span>
          </div>
        </div>
      );

    case "location_sharing":
      return (
        <div className="bubble summary-card summary-notice">
          <div className="summary-card-stack">
            <span className="summary-notice-kicker">
              <MapPin size={13} aria-hidden="true" />
              {t("messageSummary.locationSharing")}
            </span>
            {summary.title?.trim() && <span>{emojiText(summary.title.trim())}</span>}
          </div>
        </div>
      );

    case "file_upload":
      return (
        <div className="bubble summary-card summary-notice">
          <div className="summary-card-stack">
            <span className="summary-notice-kicker">
              <FileUp size={13} aria-hidden="true" />
              {t("messageSummary.fileUpload")}
            </span>
            {summary.filename?.trim() && <span>{emojiText(summary.filename.trim())}</span>}
          </div>
        </div>
      );

    case "group_announcement":
      return (
        <div className="bubble summary-card summary-notice">
          <div className="summary-card-stack">
            <span className="summary-notice-kicker">
              <Megaphone size={13} aria-hidden="true" />
              {t("messageSummary.groupAnnouncement")}
            </span>
            <span>{emojiText(summary.text)}</span>
          </div>
        </div>
      );

    default:
      return null;
  }
}
