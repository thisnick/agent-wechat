import { emojiText } from "./emoji-text.ts";
import { useGroupPins } from "./group-pins-context.tsx";
import { t } from "./i18n.ts";
import { CloseButton } from "./primitives/icon-button.tsx";
import { Icon } from "./ui.tsx";

/**
 * Quiet, dismissible 1-line strip below the group header showing the latest pinned message
 * and a count pill that opens the side panel's Pinned messages list.
 */
export function GroupPinBanner({ resolveName }: { resolveName: (id: string) => string }) {
  const groupPins = useGroupPins();
  if (!groupPins?.isOrdinaryJoinedGroup || !groupPins.supported || groupPins.pins.length === 0 || groupPins.bannerDismissed) {
    return null;
  }

  const latest = groupPins.pins[0];
  const sender = latest.senderId ? resolveName(latest.senderId) : "";
  const preview = sender ? `${sender}: ${latest.summary}` : latest.summary;

  return (
    <section className="group-pin-banner" aria-label={t("groupPins.pinnedMessages")}>
      <span className="group-pin-banner-icon" aria-hidden="true">
        <Icon name="pin" />
      </span>
      <button
        type="button"
        className="group-pin-banner-body"
        onClick={() => {
          if (latest.messageId) {
            void groupPins.jumpToPin(latest).then((outcome) => {
              if (outcome === "unavailable") groupPins.openDetailsToPins();
            });
          } else {
            groupPins.openDetailsToPins();
          }
        }}
      >
        <span className="group-pin-banner-label">{t("groupPins.pinnedLabel")}</span>
        <span className="group-pin-banner-text">{emojiText(preview)}</span>
      </button>
      <div className="group-pin-banner-actions">
        <button type="button" className="group-pin-count-btn" onClick={groupPins.openDetailsToPins}>
          {t("groupPins.pinnedCount", { count: groupPins.pins.length })}
        </button>
        <CloseButton size="sm" className="group-pin-banner-dismiss" label={t("groupPins.hidePinnedBar")} onClick={groupPins.dismissBanner} />
      </div>
    </section>
  );
}
