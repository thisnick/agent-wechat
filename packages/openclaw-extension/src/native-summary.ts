import type { MessageSummary } from "@agent-wechat/shared";

function formatDuration(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds));
  const hrs = Math.floor(whole / 3600);
  const mins = Math.floor((whole % 3600) / 60);
  const secs = whole % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return hrs > 0 ? `${pad(hrs)}:${pad(mins)}:${pad(secs)}` : `${pad(mins)}:${pad(secs)}`;
}

const CALL_OUTCOMES: Record<string, string> = {
  connected: "Duration",
  not_connected: "Not connected",
  canceled: "Canceled",
  canceled_by_peer: "Canceled by other user",
  declined: "Declined",
  declined_by_peer: "Declined by other user",
  busy: "Line busy",
  busy_peer: "Line busy",
  not_answered: "Not answered",
  not_answered_by_peer: "Not answered",
  answered_elsewhere: "Already answered on another device",
  declined_elsewhere: "Declined on another device",
  ended: "Call ended",
  unsupported_by_peer: "Other user cannot accept calls",
};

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

export function isKnownNativeSummary(summary: MessageSummary | null | undefined): summary is MessageSummary {
  return !!summary && KNOWN_SUMMARY_KINDS.has(summary.kind);
}

/**
 * Strip per-read local/ephemeral enrichment fields so custody hashes and
 * pre-dispatch rechecks stay stable across list vs. single-message reads.
 */
export function comparableNativeSummary(summary: MessageSummary): MessageSummary {
  if (summary.kind !== "contact_card") return summary;
  const { recipientRef: _recipientRef, contactId: _contactId, isSelf: _isSelf, avatarAvailable: _avatarAvailable, ...stable } = summary;
  return stable;
}

export function sameNativeSummary(a: MessageSummary | null | undefined, b: MessageSummary | null | undefined): boolean {
  if (!a || !b) return !a && !b;
  return JSON.stringify(comparableNativeSummary(a)) === JSON.stringify(comparableNativeSummary(b));
}

export function summaryQuoteLabel(summary: MessageSummary): string {
  switch (summary.kind) {
    case "contact_card":
      return "contact card";
    case "call":
      return summary.media === "video" ? "video call" : summary.media === "voice" ? "voice call" : "call";
    case "note":
      return "note";
    case "mini_program":
      return "Mini Program";
    case "channels_live":
      return "Channels Live";
    case "transfer":
      return "transfer";
    case "red_packet":
      return "red packet";
    case "split_bill":
      return "split bill";
    case "location_sharing":
      return "location sharing notice";
    case "file_upload":
      return "file upload notice";
    case "group_announcement":
      return "group announcement";
    case "group_note":
      return "Group Note";
    case "official_account_articles":
      return "Official Account articles";
    case "template_notification":
      return "notification";
    default:
      return "message";
  }
}

export function formatNativeSummary(summary: MessageSummary, fallback?: string | null): string {
  switch (summary.kind) {
    case "contact_card": {
      const kindLabel =
        summary.cardKind === "official_account"
          ? "Official Account"
          : summary.cardKind === "wecom"
            ? "WeCom"
            : summary.cardKind === "customer_support"
              ? "Customer Support"
              : summary.cardKind === "photo_account"
                ? "Photo Account"
                : summary.cardKind === "channels"
                  ? "Channels"
                  : "Personal";
      const nickname = summary.nickname?.trim();
      const rawUsername = summary.username?.trim();
      const username = rawUsername && !rawUsername.endsWith("@stranger") ? rawUsername : undefined;
      const name = nickname || username || "Unknown";
      const alias = summary.alias?.trim();
      const region = summary.region?.trim();
      const extra = [
        summary.verified ? "Verified" : undefined,
        summary.organization?.trim(),
        summary.certInfo?.trim(),
        alias ? `WeChat ID: ${alias}` : undefined,
        username && username !== name ? `Username: ${username}` : undefined,
        region ? `Region: ${region}` : undefined,
      ]
        .filter(Boolean)
        .join(" · ");
      return `[Contact card (${kindLabel})] ${name}${extra ? ` (${extra})` : ""}`;
    }
    case "call": {
      const header = summary.media === "video" ? "Video call" : summary.media === "voice" ? "Voice call" : "Call";
      if (summary.displayText?.trim()) return `[${header}] ${summary.displayText.trim()}`;
      const duration = summary.durationSeconds && summary.durationSeconds > 0 ? formatDuration(summary.durationSeconds) : null;
      const outcome = summary.outcome ? CALL_OUTCOMES[summary.outcome] : undefined;
      if (outcome && duration && (summary.outcome === "connected" || summary.outcome === "ended")) {
        return `[${header}] ${outcome} ${duration}`;
      }
      if (outcome) return `[${header}] ${outcome}`;
      if (duration) return `[${header}] Duration ${duration}`;
      return `[${header}]`;
    }
    case "note":
      return ["[Note]", summary.title?.trim(), summary.excerpt?.trim()].filter(Boolean).join("\n");
    case "mini_program": {
      const tag = summary.isProfileCard ? "[Mini Program card]" : summary.appName?.trim() ? `[Mini Program · ${summary.appName.trim()}]` : "[Mini Program]";
      return [tag, summary.title?.trim(), summary.description?.trim()].filter(Boolean).join("\n");
    }
    case "channels_live": {
      const tag = summary.hostName?.trim() ? `[Channels Live · ${summary.hostName.trim()}]` : "[Channels Live]";
      return [tag, summary.title?.trim()].filter(Boolean).join("\n");
    }
    case "transfer": {
      const detail = [summary.amountText?.trim(), summary.memo?.trim()].filter(Boolean).join(" — ");
      return `[WeChat Transfer (${summary.status})${detail ? `: ${detail}` : ""}; read-only, cannot accept or reject]`;
    }
    case "red_packet": {
      const detail = summary.greeting?.trim();
      return `[WeChat Red Packet (${summary.status})${detail ? `: ${detail}` : ""}; read-only, cannot open]`;
    }
    case "split_bill": {
      const detail = summary.title?.trim();
      return `[Split Bill (${summary.involvement})${detail ? `: ${detail}` : ""}; read-only]`;
    }
    case "location_sharing":
      return summary.title?.trim() ? `[Location sharing notice]\n${summary.title.trim()}` : "[Location sharing notice]";
    case "file_upload":
      return summary.filename?.trim() ? `[File uploading] ${summary.filename.trim()}` : "[File uploading]";
    case "group_announcement":
      return `[Group announcement]\n${summary.text}`;
    case "group_note": {
      // The body is the note's whole text: title, example line, numbered entries and extra text.
      const head = [summary.title?.trim(), summary.format?.trim()].filter(Boolean).join("\n");
      const entries = summary.entries.map((entry, index) => `${index + 1}. ${entry.text}`).join("\n");
      const text = fallback?.trim() || [head, entries, summary.extra?.trim()].filter(Boolean).join("\n\n");
      return `[Group Note]\n${text}`;
    }
    case "official_account_articles": {
      const tag = summary.accountName?.trim() ? `[Official Account · ${summary.accountName.trim()}]` : "[Official Account]";
      const lines: string[] = [tag];
      for (const item of summary.items) {
        const title = item.title.trim();
        const digest = item.digest?.trim();
        const url = item.url?.trim();
        const heading = title || digest || url || `Article ${item.index + 1}`;
        lines.push(`${item.index + 1}. ${heading}`);
        if (digest && digest !== heading) lines.push(digest);
        if (url && url !== heading) lines.push(url);
      }
      return lines.join("\n");
    }
    case "template_notification": {
      const tag = summary.accountName?.trim() ? `[Notification · ${summary.accountName.trim()}]` : "[Notification]";
      const fields = (summary.fields ?? []).map((f) => (f.label.trim() ? `${f.label.trim()}: ${f.value}` : f.value));
      return [tag, summary.title?.trim(), summary.subtitle?.trim(), ...fields, summary.url?.trim()].filter(Boolean).join("\n");
    }
    default:
      return fallback?.trim() || "[Message]";
  }
}
