import type { MessageSummary } from "@agent-wechat/shared";
import { t } from "./i18n.ts";

export function formatCallDuration(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds));
  const hrs = Math.floor(whole / 3600);
  const mins = Math.floor((whole % 3600) / 60);
  const secs = whole % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return hrs > 0 ? `${pad(hrs)}:${pad(mins)}:${pad(secs)}` : `${pad(mins)}:${pad(secs)}`;
}

export function contactCardLabel(cardKind: Extract<MessageSummary, { kind: "contact_card" }>["cardKind"]): string {
  switch (cardKind) {
    case "official_account":
      return t("messageSummary.officialAccountCard");
    case "wecom":
      return t("messageSummary.wecomContactCard");
    case "customer_support":
      return t("messageSummary.customerSupportCard");
    case "photo_account":
      return t("messageSummary.photoAccountCard");
    case "channels":
      return t("messageSummary.channelsContactCard");
    default:
      return t("messageSummary.contactCard");
  }
}

export function callOutcomeText(summary: Extract<MessageSummary, { kind: "call" }>): string {
  if (summary.displayText?.trim()) return summary.displayText.trim();
  const duration = summary.durationSeconds && summary.durationSeconds > 0 ? formatCallDuration(summary.durationSeconds) : null;
  switch (summary.outcome) {
    case "connected":
      return duration ? t("messageSummary.callDuration", { duration }) : t("messageSummary.callEnded");
    case "not_connected":
      return t("messageSummary.callNotConnected");
    case "canceled":
      return t("messageSummary.callCanceled");
    case "canceled_by_peer":
      return t("messageSummary.callCanceledByPeer");
    case "declined":
      return t("messageSummary.callDeclined");
    case "declined_by_peer":
      return t("messageSummary.callDeclinedByPeer");
    case "busy":
    case "busy_peer":
      return t("messageSummary.callLineBusy");
    case "not_answered":
    case "not_answered_by_peer":
      return t("messageSummary.callNotAnswered");
    case "answered_elsewhere":
      return t("messageSummary.callAnsweredElsewhere");
    case "declined_elsewhere":
      return t("messageSummary.callDeclinedElsewhere");
    case "ended":
      return duration ? t("messageSummary.callEndedWithDuration", { duration }) : t("messageSummary.callEnded");
    case "unsupported_by_peer":
      return t("messageSummary.callUnsupportedByPeer");
    default:
      if (duration) return t("messageSummary.callDuration", { duration });
      return summary.media === "video" ? t("messageSummary.videoCall") : summary.media === "voice" ? t("messageSummary.voiceCall") : t("messageSummary.call");
  }
}

export function transferStatusText(status: Extract<MessageSummary, { kind: "transfer" }>["status"], direction?: string | null): string {
  const outgoing = direction === "outgoing";
  switch (status) {
    case "pending":
    case "pending_delayed":
      return outgoing ? t("messageSummary.transferWaitingForPeer") : t("messageSummary.transferPendingConfirmation");
    case "accepted":
      return t("messageSummary.transferAccepted");
    case "accepted_delayed":
      return outgoing ? t("messageSummary.transferAccepted") : t("messageSummary.transferAcceptedAwaitingDeposit");
    case "rejected":
      return t("messageSummary.transferRefunded");
    case "expired":
      return t("messageSummary.transferExpired");
    default:
      return t("messageSummary.transferViewInWechat");
  }
}

export function transferStatusBadge(status: Extract<MessageSummary, { kind: "transfer" }>["status"]): string {
  switch (status) {
    case "pending":
    case "pending_delayed":
      return t("messageSummary.statusPending");
    case "accepted":
    case "accepted_delayed":
      return t("messageSummary.statusAccepted");
    case "rejected":
      return t("messageSummary.statusRefunded");
    case "expired":
      return t("messageSummary.statusExpired");
    default:
      return t("messageSummary.statusReadOnly");
  }
}

export function redPacketStatusText(
  status: Extract<MessageSummary, { kind: "red_packet" }>["status"],
  scene?: Extract<MessageSummary, { kind: "red_packet" }>["scene"],
  direction?: string | null,
): string {
  switch (status) {
    case "opened":
      return t("messageSummary.redPacketOpened");
    case "all_opened":
      return t("messageSummary.redPacketAllOpened");
    case "expired":
      return t("messageSummary.redPacketExpired");
    case "unopened":
    default:
      if (scene === "ordinary") {
        return direction === "outgoing" ? t("messageSummary.viewRedPacket") : t("messageSummary.openRedPacket");
      }
      return t("messageSummary.viewInWechatOnPhone");
  }
}

export function redPacketStatusBadge(
  status: Extract<MessageSummary, { kind: "red_packet" }>["status"],
  scene?: Extract<MessageSummary, { kind: "red_packet" }>["scene"],
): string | null {
  switch (status) {
    case "opened":
      return t("messageSummary.redPacketOpened");
    case "all_opened":
      return t("messageSummary.redPacketAllOpened");
    case "expired":
      return t("messageSummary.statusExpired");
    default:
      return scene === "ordinary" ? null : t("messageSummary.statusReadOnly");
  }
}

export function splitBillInvolvementText(involvement: Extract<MessageSummary, { kind: "split_bill" }>["involvement"]): string {
  switch (involvement) {
    case "creator":
      return t("messageSummary.splitBillCreated");
    case "payer":
      return t("messageSummary.splitBillPaymentRequested");
    case "not_involved":
      return t("messageSummary.splitBillNoPaymentRequired");
    default:
      return t("messageSummary.viewInWechatOnPhone");
  }
}

function bracket(label: string, detail?: string | null): string {
  const trimmed = detail?.trim();
  return trimmed ? `[${label}] ${trimmed}` : `[${label}]`;
}

const KNOWN_SUMMARY_KINDS = new Set<string>([
  "contact_card",
  "call",
  "note",
  "mini_program",
  "channels_live",
  "transfer",
  "red_packet",
  "split_bill",
  "location_sharing",
  "file_upload",
  "group_announcement",
  "group_note",
  "official_account_articles",
  "template_notification",
]);

export function isKnownSummaryKind(summary: MessageSummary | null | undefined): summary is MessageSummary {
  return !!summary && KNOWN_SUMMARY_KINDS.has(summary.kind);
}

/** Localized one-line summary used in conversation list previews. */
export function formatSummaryPreview(summary: MessageSummary, direction?: string | null): string {
  switch (summary.kind) {
    case "contact_card":
      return bracket(contactCardLabel(summary.cardKind), summary.nickname || summary.username);
    case "call":
      return bracket(
        summary.media === "video" ? t("messageSummary.videoCall") : summary.media === "voice" ? t("messageSummary.voiceCall") : t("messageSummary.call"),
      );
    case "note":
      return bracket(t("messageSummary.note"), summary.title || summary.excerpt);
    case "mini_program":
      return bracket(t("messageSummary.miniProgram"), summary.title || summary.appName);
    case "channels_live":
      return bracket(t("messageSummary.channelsLive"), [summary.hostName, summary.title].filter(Boolean).join(": "));
    case "transfer": {
      const detail = [summary.amountText?.trim(), summary.status !== "unknown" ? transferStatusText(summary.status, direction) : summary.memo?.trim()]
        .filter(Boolean)
        .join(" · ");
      return bracket(t("messageSummary.transfer"), detail);
    }
    case "red_packet":
      return bracket(t("messageSummary.redPacket"), summary.greeting);
    case "split_bill":
      return bracket(t("messageSummary.splitBill"), summary.title);
    case "location_sharing":
      return bracket(t("messageSummary.locationSharing"), summary.title);
    case "file_upload":
      // As in WeChat, a file still uploading previews like the file it becomes.
      return bracket(t("threadPreview.labelFile"), summary.filename);
    case "group_announcement":
      return bracket(t("messageSummary.groupAnnouncement"), summary.text);
    case "group_note":
      return bracket(t("messageSummary.groupNote"), summary.title);
    case "official_account_articles": {
      const firstTitle = summary.items[0]?.title?.trim();
      const label = summary.accountName?.trim() || t("messageSummary.officialAccountArticles");
      const total = Math.max(summary.items.length, summary.totalCount ?? summary.items.length);
      if (total > 1) {
        const detail = firstTitle ? `${firstTitle} (+${total - 1})` : t("messageSummary.articleCount", { count: total });
        return bracket(label, detail);
      }
      return bracket(label, firstTitle);
    }
    case "template_notification":
      return bracket(summary.accountName?.trim() || t("messageSummary.templateNotification"), summary.title || summary.subtitle);
    default:
      return t("threadPreview.unsupportedMessage");
  }
}

/** Localized one-line summary used inside quoted-reply excerpts. */
export function formatSummaryQuote(summary: MessageSummary, direction?: string | null): string {
  switch (summary.kind) {
    case "contact_card": {
      const name = summary.nickname || summary.username || "";
      const detail = name && summary.organization ? `${name} (${summary.organization})` : name || summary.organization;
      return bracket(contactCardLabel(summary.cardKind), detail);
    }
    case "channels_live":
      return summary.hostName?.trim()
        ? bracket(
            t("messageSummary.channelsLive"),
            t("messageSummary.channelsLiveByHost", {
              host: summary.hostName.trim(),
            }),
          )
        : formatSummaryPreview(summary, direction);
    default:
      return formatSummaryPreview(summary, direction);
  }
}
