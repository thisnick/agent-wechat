import { useEffect, useState } from "react";
import type { GroupPin } from "@agent-wechat/shared";
import { emojiText } from "./emoji-text.ts";
import { MAX_GROUP_PINS } from "./group-admin-helpers.ts";
import { useGroupPins } from "./group-pins-context.tsx";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import { IconButton } from "./primitives/icon-button.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { Icon } from "./ui.tsx";

/**
 * Side-panel section in GroupSettings displaying the group's pinned messages, count,
 * live refresh, jump-to-message navigation, and owner/admin unpin controls.
 */
export function GroupPinsSection({ canManage, resolveSender }: { canManage: boolean; resolveSender: (senderId: string) => string }) {
  const groupPins = useGroupPins();
  const [jumpNotice, setJumpNotice] = useState("");

  useEffect(() => {
    if (!jumpNotice) return;
    const timer = setTimeout(() => setJumpNotice(""), 3000);
    return () => clearTimeout(timer);
  }, [jumpNotice]);

  if (!groupPins?.isOrdinaryJoinedGroup || !groupPins.supported) return null;

  const allowUnpin = canManage && groupPins.canManage;

  const handleJump = (pin: GroupPin) => {
    setJumpNotice("");
    void groupPins.jumpToPin(pin).then((outcome) => {
      if (outcome === "unavailable") setJumpNotice(t("groupPins.jumpUnavailable"));
    });
  };

  return (
    <div className="group-pins-section" ref={groupPins.registerPinsSection}>
      <div className="group-pins-head">
        <div className="section-head">
          {t("groupPins.pinnedMessages")}
          {groupPins.loaded && <small className="group-pins-count">{t("groupPins.countOfMax", { count: groupPins.pins.length, max: MAX_GROUP_PINS })}</small>}
          <InfoPopover label={t("groupPins.aboutPinnedMessages")} description={t("groupPins.aboutPinnedMessagesBody")} align="end" />
        </div>
        <IconButton
          icon="refresh"
          size="sm"
          className="group-pins-refresh"
          label={t("groupPins.refreshPinnedMessages")}
          disabled={groupPins.loading || !groupPins.connected}
          onClick={() => void groupPins.refresh()}
        />
      </div>

      {groupPins.loading && groupPins.pins.length === 0 && (
        <div className="group-pins-loading" role="status">
          <Spinner size="xs" tone="accent" />
          <span>{t("groupPins.loading")}</span>
        </div>
      )}

      {groupPins.error && (
        <div className="group-pins-error" role="alert">
          <Icon name="alert" />
          <div className="group-pins-error-copy">
            <span>{groupPins.error.message}</span>
            <button
              type="button"
              className="group-pins-error-action"
              disabled={groupPins.loading || !groupPins.connected}
              onClick={() => void groupPins.refresh()}
            >
              {t("groupPins.refreshPins")}
            </button>
          </div>
        </div>
      )}

      {groupPins.loaded && !groupPins.loading && !groupPins.error && groupPins.pins.length === 0 && <p className="group-pins-empty">{t("groupPins.empty")}</p>}

      {groupPins.pins.length > 0 && (
        <div className="group-pins-list">
          {groupPins.pins.map((pin) => {
            const sender = pin.senderId ? resolveSender(pin.senderId) : "";
            const body = (
              <>
                <span className="group-pin-item-text">{emojiText(pin.summary)}</span>
                {sender && <span className="group-pin-item-meta">{sender}</span>}
              </>
            );
            return (
              <div key={pin.id} className={`group-pin-item${pin.messageId ? " is-jumpable" : ""}`}>
                {pin.messageId ? (
                  <button type="button" className="group-pin-item-main" onClick={() => handleJump(pin)}>
                    {body}
                  </button>
                ) : (
                  <div className="group-pin-item-main">{body}</div>
                )}
                {allowUnpin && (
                  <IconButton
                    icon="unpin"
                    size="sm"
                    className="group-pin-unpin"
                    label={t("groupPins.unpinMessage")}
                    disabled={groupPins.busy}
                    onClick={() => groupPins.requestUnpin(pin)}
                  />
                )}
              </div>
            );
          })}
        </div>
      )}

      {jumpNotice && (
        <p className="group-pins-status" role="status">
          {jumpNotice}
        </p>
      )}
    </div>
  );
}
