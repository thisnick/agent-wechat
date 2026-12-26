import { useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import { isFavoritableMessage, isPinnableGroupMessage, type NativeMessage } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { useGroupPins } from "./group-pins-context.tsx";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";
import { canRecall } from "./message-recall.ts";
import { canRemindMessage } from "./message-reminders-helpers.ts";
import { useReminderActions } from "./message-reminders.tsx";
import {
  canTranslateMessage,
  EMPTY_READING_ENTRY,
  effectiveTranslation,
  normalizeTranslationLanguage,
  translationLanguageLabel,
  usePreferredTranslationLanguage,
} from "./message-reading.ts";
import { messagePresentation } from "./message-presentation.ts";
import { useMediaViewer } from "./media-viewer-context.ts";
import { useReply } from "./reply-context.ts";
import { canReply } from "./reply.ts";
import { useForward } from "./forward-context.ts";
import { canForwardMessage } from "./forward-helpers.ts";
import { useMomentComposer } from "./moments/moment-composer-context.tsx";
import { prefillFromMessage } from "./moments/moment-composer-state.ts";
import { messageSummary } from "./thread-preview.ts";
import { emojiText } from "./emoji-text.ts";
import { Button, Icon } from "./ui.tsx";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { MessageMenu } from "./message-menu.tsx";
import { waitStickerJob } from "./stickers.tsx";

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_READING_SNAPSHOT = () => EMPTY_READING_ENTRY;

export function MessageActions({ message, connection }: { message: NativeMessage; connection: Connection }) {
  const gallery = useMediaViewer();
  const composer = useReply();
  const forward = useForward();
  const momentComposer = useMomentComposer();
  const reminderActions = useReminderActions();
  const preferredLang = usePreferredTranslationLanguage();
  const reading = connection.messageReading;
  const readingEntry = useSyncExternalStore(
    reading ? reading.subscribe : NOOP_SUBSCRIBE,
    reading ? () => reading.entry(message.accountId, message.id) : EMPTY_READING_SNAPSHOT,
    EMPTY_READING_SNAPSHOT,
  );
  const groupPins = useGroupPins();
  const presentation = messagePresentation(message);
  const copyable = ["text", "reply", "forwarded", "link", "summary", "group_note"].includes(presentation) && !!message.body;
  const photo = [3, 43].includes(message.type) && !message.recall && gallery;
  const sticker = message.type === 47 && !message.recall && connection.session.snapshot().capabilities.stickers === true;
  const forwardable = !!forward?.enabled && canForwardMessage(message);
  const selectable = !!forward && (forward.enabled || forward.downloadEnabled || !!forward.recallEnabled) && forward.canSelect(message);
  const favoritable = isFavoritableMessage(message);
  const remindable = Boolean(reminderActions && connection.messageReminders && canRemindMessage(message));
  const momentShare = momentComposer ? prefillFromMessage(message) : null;
  const activeTranslation = effectiveTranslation(message, readingEntry);
  const translatable =
    Boolean(reading) && canTranslateMessage(message) && (!activeTranslation || normalizeTranslationLanguage(activeTranslation.to) !== preferredLang);
  const translateLangLabel = translationLanguageLabel(preferredLang);
  const existingPin = groupPins?.canManage && groupPins.groupId === message.threadId ? groupPins.findPin(message) : undefined;
  const groupPinAction =
    groupPins?.canManage && groupPins.groupId === message.threadId ? (existingPin ? "unpin" : isPinnableGroupMessage(message) ? "pin" : null) : null;
  const saveKey = useRef(crypto.randomUUID()),
    saveBusy = useRef(false),
    favoriteBusy = useRef(false);
  const [status, setStatus] = useState<{ text: string; persistent?: boolean } | null>(null);
  useEffect(() => {
    if (!status || status.persistent) return;
    const timer = setTimeout(() => setStatus(null), 2500);
    return () => clearTimeout(timer);
  }, [status]);
  if (forward?.selecting) return null;
  const hasMenu = copyable || photo || sticker || selectable || favoritable || remindable || translatable || Boolean(momentShare) || Boolean(groupPinAction);
  return (
    <>
      <div className="message-actions" role="toolbar" aria-label={t("messageActions.messageActions")}>
        {composer?.enabled && canReply(message) && (
          <Button key="reply" icon="reply" label={t("messageActions.reply")} onClick={() => composer.reply(message)} />
        )}
        {forwardable && <Button key="forward" icon="forward" label={t("forward.forward")} onClick={() => forward.forwardOne(message)} />}
        {translatable && reading && (
          <Button
            key="translate"
            icon="languages"
            label={t("messageTranslation.translate")}
            disabled={Boolean(readingEntry.translatingTo || readingEntry.clearingTranslation)}
            onClick={() => void reading.requestTranslate(message, preferredLang)}
          />
        )}
        {canRecall(message) && <RecallButton key="recall" message={message} connection={connection} />}
        {hasMenu && (
          <MessageMenu key="more">
            {(close) => (
              <>
                {translatable && reading && (
                  <button
                    key="translate-message"
                    type="button"
                    role="menuitem"
                    disabled={Boolean(readingEntry.translatingTo || readingEntry.clearingTranslation)}
                    onClick={() => {
                      close();
                      void reading.requestTranslate(message, preferredLang);
                    }}
                  >
                    {t("messageTranslation.translateTo", { language: translateLangLabel })}
                  </button>
                )}
                {remindable && reminderActions && (
                  <button
                    key="remind-message"
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      close();
                      reminderActions.openSetReminder(message);
                    }}
                  >
                    {t("messageReminders.remindMeMenu")}
                  </button>
                )}
                {groupPinAction && (
                  <button
                    key={groupPinAction === "unpin" ? "unpin-in-group" : "pin-in-group"}
                    type="button"
                    role="menuitem"
                    disabled={groupPins?.busy}
                    onClick={() => {
                      close();
                      if (groupPinAction === "unpin" && existingPin) groupPins?.requestUnpin(existingPin);
                      else groupPins?.requestPin(message);
                    }}
                  >
                    <Icon name={groupPinAction === "unpin" ? "unpin" : "pin"} />
                    {groupPinAction === "unpin" ? t("groupPins.unpinFromGroup") : t("groupPins.pinInGroup")}
                  </button>
                )}
                {momentShare && momentComposer && (
                  <button
                    key="share-to-moments"
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      close();
                      momentComposer.openComposer(momentShare);
                    }}
                  >
                    {t("moments.shareToMoments")}
                  </button>
                )}
                {favoritable && (
                  <button
                    key="favorite-message"
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      if (favoriteBusy.current) return;
                      favoriteBusy.current = true;
                      setStatus({ text: t("favorites.savingToFavorites"), persistent: true });
                      void connection.session.client
                        .addFavorite(message.accountId, { messageId: message.id })
                        .then((result) => {
                          if (result.outcome === "applied") setStatus({ text: t("favorites.savedToFavorites") });
                          else if (result.outcome === "unconfirmed") setStatus({ text: t("favorites.saveUnconfirmedShort") });
                          else setStatus({ text: t("favorites.saveRefused") });
                        })
                        .catch((error) => setStatus({ text: readableError(error) }))
                        .finally(() => {
                          favoriteBusy.current = false;
                        });
                      close();
                    }}
                  >
                    {t("favorites.favoriteAction")}
                  </button>
                )}
                {selectable && (
                  <button
                    key="select-messages"
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      forward.startSelect(message);
                      close();
                    }}
                  >
                    {t("forward.selectMessages")}
                  </button>
                )}
                {sticker && (
                  <button
                    key="save-sticker"
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      if (saveBusy.current) return;
                      saveBusy.current = true;
                      setStatus({ text: t("stickers.saving"), persistent: true });
                      const client = connection.session.client,
                        account = message.accountId;
                      void (async () => {
                        let asset = (await client.mediaAssets(account, message.id)).items.find(
                          (item) => item.kind === "sticker" && item.variant === "original",
                        );
                        if (!asset) throw Error(t("stickers.originalUnavailable"));
                        if (asset.state !== "available") {
                          await waitStickerJob(
                            client,
                            account,
                            await client.transferMedia(account, { messageId: message.id, assetId: asset.id, quality: "original" }),
                          );
                          asset = (await client.mediaAssets(account, message.id)).items.find((item) => item.id === asset!.id);
                        }
                        if (!asset || asset.state !== "available") throw Error(t("stickers.originalUnavailable"));
                        await waitStickerJob(
                          client,
                          account,
                          await client.addCustomSticker(account, { source: { kind: "message", messageId: message.id, assetId: asset.id } }, saveKey.current),
                        );
                        setStatus({ text: t("stickers.savedReceived") });
                      })()
                        .catch((error) => setStatus({ text: error instanceof Error ? error.message : t("stickers.originalUnavailable") }))
                        .finally(() => {
                          saveBusy.current = false;
                        });
                      close();
                    }}
                  >
                    {t("stickers.saveReceived")}
                  </button>
                )}
                {copyable && (
                  <button
                    key="copy-text"
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      void navigator.clipboard
                        .writeText(message.body!)
                        .then(() => setStatus({ text: t("messageActions.copied") }))
                        .catch(() => setStatus({ text: t("messageActions.couldnTCopyText") }));
                      close();
                    }}
                  >
                    {t("messageActions.copyText")}
                  </button>
                )}
                {photo && (
                  <button
                    key="open-photo"
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      gallery.open(message);
                      close();
                    }}
                  >
                    {message.type === 43 ? t("messageActions.openVideo") : t("messageActions.openPhoto")}
                  </button>
                )}
              </>
            )}
          </MessageMenu>
        )}
      </div>
      {status && (
        <small className="message-action-status" role="status">
          {status.text}
        </small>
      )}
    </>
  );
}

function RecallButton({ message, connection }: { message: NativeMessage; connection: Connection }) {
  const model = connection.messageRecall(message);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const [confirming, setConfirming] = useState(false);
  useEffect(() => {
    if (state.operation?.state === "succeeded") void connection.session.refreshMessage(message.accountId, message.id).catch(() => {});
  }, [connection.session, message.accountId, message.id, state.operation?.state]);
  const label = state.busy ? t("messageActions.recalling") : state.uncertain ? t("messageActions.checkRecall") : t("messageActions.recall");
  return (
    <>
      <span className="recall-action">
        <Button
          icon="recall"
          label={label}
          disabled={state.busy || (!!state.operation && !state.uncertain)}
          onClick={() => {
            if (state.operation) void model.check();
            else setConfirming(true);
          }}
        />
        {state.error && (
          <span className="recall-error" role="status">
            {state.error}
          </span>
        )}
      </span>
      {confirming && (
        <RecallConfirmation
          message={message}
          close={() => setConfirming(false)}
          confirm={() => {
            setConfirming(false);
            const current = connection.session.snapshot();
            const target = current.messages.find((item) => item.id === message.id);
            if (
              current.account === message.accountId &&
              current.selected === message.threadId &&
              target &&
              target.serverId === message.serverId &&
              canRecall(target)
            )
              void model.recall();
          }}
        />
      )}
    </>
  );
}

export function RecallConfirmation({ message, close, confirm }: { message: NativeMessage; close: () => void; confirm: () => void }) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  const heading = useId();
  const description = useId();
  return (
    <Dialog
      className="modal recall-confirm"
      size="sm"
      labelledBy={heading}
      describedBy={description}
      initialFocusRef={cancelRef}
      closeOnBackdrop={false}
      onClose={close}
    >
      <ModalHeader title={t("messageActions.recallMessage")} titleId={heading} />
      <p id={description}>{t("messageActions.canTUndone")}</p>
      <blockquote className="recall-preview">{emojiText(messageSummary(message, t("messageActions.you")).text).slice(0, 240)}</blockquote>
      <div className="recall-confirm-actions">
        <button ref={cancelRef} className="secondary" onClick={close}>
          {t("messageActions.cancel")}
        </button>
        <button className="primary" onClick={confirm}>
          {t("messageActions.recall")}
        </button>
      </div>
    </Dialog>
  );
}
