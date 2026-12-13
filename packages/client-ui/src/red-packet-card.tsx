import { useContext, useState } from "react";
import { ChevronRight, Gift } from "lucide-react";
import type { MessageSummary } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { ForwardContext } from "./forward-context.ts";
import { t } from "./i18n.ts";
import { redPacketStatusBadge, redPacketStatusText } from "./message-summary-text.ts";
import { RedPacketDialog } from "./red-packet-dialog.tsx";

export type RedPacketSummary = Extract<MessageSummary, { kind: "red_packet" }>;

/**
 * Interactive bubble for ordinary WeChat Red Packets (`scene === "ordinary"`),
 * opening the cover and receipt details dialog on click. Enterprise and unknown
 * red packet scenes remain read-only.
 */
export function RedPacketCard({
  summary,
  direction,
  connection,
  account,
  messageId,
}: {
  summary: RedPacketSummary;
  direction?: string | null;
  connection?: Connection;
  account?: string;
  messageId?: string;
}) {
  const forward = useContext(ForwardContext);
  const [open, setOpen] = useState(false);
  const settled = summary.status === "opened" || summary.status === "all_opened" || summary.status === "expired";
  const interactive = summary.scene === "ordinary" && Boolean(connection && account && messageId) && !forward?.selecting;
  const greeting = summary.greeting?.trim() || t("messageSummary.redPacket");
  const badge = redPacketStatusBadge(summary.status, summary.scene);
  const content = (
    <>
      <div className="summary-card-body">
        <span className="summary-card-icon" aria-hidden="true">
          <Gift size={18} />
        </span>
        <div className="summary-card-copy">
          <span className="summary-card-title">{emojiText(greeting)}</span>
          <span className="summary-card-sub">{redPacketStatusText(summary.status, summary.scene, direction)}</span>
        </div>
      </div>
      <div className="summary-card-foot">
        <span>{t("messageSummary.redPacket")}</span>
        <span className="summary-card-foot-end">
          {badge && <span className="summary-badge is-redpacket">{badge}</span>}
          {interactive && <ChevronRight size={13} className="summary-card-chevron" aria-hidden="true" />}
        </span>
      </div>
    </>
  );

  if (!interactive) {
    return <div className={`bubble summary-card summary-redpacket${settled ? " is-settled" : ""}`}>{content}</div>;
  }

  return (
    <>
      <button
        type="button"
        className={`bubble summary-card summary-redpacket is-interactive${settled ? " is-settled" : ""}`}
        aria-haspopup="dialog"
        aria-label={t("redPacket.cardAction", { greeting })}
        onClick={() => setOpen(true)}
      >
        {content}
      </button>
      {open && connection && account && messageId && (
        <RedPacketDialog connection={connection} account={account} messageId={messageId} fallbackGreeting={summary.greeting} close={() => setOpen(false)} />
      )}
    </>
  );
}
