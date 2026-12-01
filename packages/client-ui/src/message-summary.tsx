import {
  ArrowLeftRight,
  Building2,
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
import { t } from "./i18n.ts";
import { emojiText } from "./emoji-text.ts";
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

export function MessageSummaryCard({
  summary,
  direction,
}: {
  summary: MessageSummary;
  direction?: string | null;
}) {
  switch (summary.kind) {
    case "contact_card": {
      const displayName =
        summary.nickname?.trim() ||
        summary.username?.trim() ||
        contactCardLabel(summary.cardKind);
      const subline =
        summary.certInfo?.trim() ||
        summary.alias?.trim() ||
        (summary.nickname?.trim() ? summary.username?.trim() : undefined);
      const Icon =
        summary.cardKind === "wecom" || summary.cardKind === "customer_support"
          ? Building2
          : UserRound;
      return (
        <div className="bubble summary-card summary-contact-card">
          <div className="summary-card-body">
            <span className="summary-card-icon" aria-hidden="true">
              <Icon size={18} />
            </span>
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
          </div>
        </div>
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
