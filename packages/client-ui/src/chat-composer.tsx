import type { Dispatch, RefObject, SetStateAction } from "react";
import { isClawBotChat, type QuoteSendReference } from "@agent-wechat/shared";
import { richText, t } from "./i18n.ts";
import type { Connection } from "./connection.ts";
import type { HubSession, SessionState } from "./session.ts";
import { Button, Icon } from "./ui.tsx";
import { AttachmentPicker, AttachmentTray } from "./attachment-picker.tsx";
import { StickerPicker, StickerDraftPreview, type StickerDraft } from "./stickers.tsx";
import { ContactCardPicker, ContactCardDraftPreview } from "./contact-cards.tsx";
import { canSendGroupNote } from "./group-note.tsx";
import { GroupNoteStarter } from "./group-note-dialog.tsx";
import { LocationPinStarter } from "./send-location-dialog.tsx";
import type { ContactCardDraft } from "./contact-card-helpers.ts";
import type { AttachmentDraft } from "./attachment-drafts.ts";
import { ComposerHelp } from "./composer-help.tsx";
import { canQuoteMediaCapability, canQuoteTextCapability, planComposerReply } from "./composer-reply.ts";
import { ForwardSelectionBar } from "./forward-messages.tsx";
import type { useMessageSelection } from "./message-selection.ts";
import { MentionEditor } from "./mention-editor.tsx";
import { allMentionProblem, removeAllMentions, type MentionToken } from "./mentions.ts";
import { ReplyPreview } from "./chat-message.tsx";
import { buildQuoteSendReference, type ReplyDraft } from "./selection-quote.ts";
import "./chat-composer.css";

/** The bottom of a conversation: the message composer, or the bar for the selected messages while selecting. */
export function ChatComposer({
  connection,
  session,
  state,
  simulator,
  active,
  selectedName,
  name,
  msgSelection,
  forwardEnabled,
  downloadEnabled,
  recallEnabled = false,
  composerInput,
  messageInput,
  mentionInput,
  composing,
  focusMessage,
  draftKey,
  draft,
  changeDraft,
  send,
  acknowledgeComposer,
  stickerDraft,
  putSticker,
  contactCardDraft,
  putContactCard,
  reply,
  replyInvalid,
  pendingQuote,
  quoteRestoring,
  clearReply,
  attachments,
  attachmentSendError,
  inlineEditor,
  inlineCapable,
  draftMentions,
  allowAllMention,
  allMentionBlocked,
  mentionOpen,
  setMentionOpen,
  mentionProblems,
  setMentionProblems,
}: {
  connection: Connection;
  session: HubSession;
  state: SessionState;
  simulator: boolean;
  active: boolean;
  selectedName: string;
  name: (id: string) => string;
  msgSelection: ReturnType<typeof useMessageSelection>;
  forwardEnabled: boolean;
  downloadEnabled: boolean;
  recallEnabled?: boolean;
  composerInput: RefObject<HTMLDivElement | null>;
  messageInput: RefObject<HTMLTextAreaElement | null>;
  mentionInput: RefObject<HTMLDivElement | null>;
  composing: RefObject<boolean>;
  focusMessage: () => void;
  draftKey: string;
  draft: string;
  changeDraft: (text: string, tokens?: MentionToken[]) => void;
  send: () => void;
  acknowledgeComposer: () => void;
  stickerDraft: StickerDraft | undefined;
  putSticker: (target: string, draft?: StickerDraft) => void;
  contactCardDraft: ContactCardDraft | undefined;
  putContactCard: (target: string, draft?: ContactCardDraft) => void;
  reply: ReplyDraft | undefined;
  replyInvalid: boolean;
  pendingQuote: RefObject<QuoteSendReference | undefined>;
  quoteRestoring: boolean;
  clearReply: () => void;
  attachments: AttachmentDraft;
  attachmentSendError: { target: string; message: string } | null;
  inlineEditor: boolean;
  inlineCapable: boolean;
  draftMentions: MentionToken[];
  allowAllMention: boolean;
  allMentionBlocked: boolean;
  mentionOpen: number;
  setMentionOpen: Dispatch<SetStateAction<number>>;
  mentionProblems: Record<string, boolean>;
  setMentionProblems: Dispatch<SetStateAction<Record<string, boolean>>>;
}) {
  // The ClawBot send service takes text and media, not stickers, contact cards, locations or sets.
  const clawBot = isClawBotChat(state.selected);
  const replyQuote = reply ? buildQuoteSendReference(reply) : undefined;
  const replyPlan = planComposerReply({
    hasReply: !!reply,
    hasPartialQuote: !!reply?.partial,
    hasText: !!draft.trim(),
    files: attachments.files,
    hasSticker: !!stickerDraft,
    hasContactCard: !!contactCardDraft,
    quotedTextSend: canQuoteTextCapability(state.capabilities),
    quotedMediaSend: canQuoteMediaCapability(state.capabilities),
    replyQuote,
    stickerAttempt: stickerDraft,
  });
  return (
    <div className="composer-wrap">
      {msgSelection.selectingForThread ? (
        <ForwardSelectionBar
          selectedMessages={msgSelection.selectedMessages}
          forwardEnabled={forwardEnabled}
          downloadEnabled={downloadEnabled}
          recallEnabled={recallEnabled}
          onForwardSeparate={() => msgSelection.openForward("separate")}
          onForwardCombine={() => msgSelection.openForward("combine")}
          onDownload={msgSelection.openDownload}
          onBatchRecall={msgSelection.openBatchRecall}
          onCancel={msgSelection.clearSelection}
        />
      ) : (
        <div className="composer" ref={composerInput}>
          {state.account && stickerDraft && (
            <StickerDraftPreview
              connection={connection}
              account={state.account}
              draft={stickerDraft}
              mismatch={replyPlan.stickerMismatch}
              remove={() => putSticker(draftKey)}
            />
          )}
          {state.account && contactCardDraft && (
            <ContactCardDraftPreview connection={connection} account={state.account} draft={contactCardDraft} remove={() => putContactCard(draftKey)} />
          )}
          {!reply && pendingQuote.current && (
            <div className="composer-reply">
              <span className="reply-source">{quoteRestoring ? t("main.loadingReply") : t("main.quotedMessageUnavailable")}</span>
              <Button icon="close" label={t("main.removeReply")} onClick={clearReply} />
            </div>
          )}
          {reply && <ReplyPreview reply={reply} name={name} invalid={replyInvalid} cancel={clearReply} />}
          <AttachmentTray
            draft={attachments}
            remove={(id) => {
              connection.attachmentDrafts.remove(state.account!, state.selected!, id);
              focusMessage();
            }}
            quality={(original) => connection.attachmentDrafts.quality(state.account!, state.selected!, original ? "original" : "normal")}
            asSet={
              clawBot
                ? undefined
                : (value) => {
                    if (state.account && state.selected) connection.attachmentDrafts.asSet(state.account, state.selected, value);
                  }
            }
          />
          {attachmentSendError?.target === draftKey && (
            <p className="attachment-error" role="alert">
              {attachmentSendError.message}
            </p>
          )}
          {replyPlan.helpText && <p className="field-help">{replyPlan.helpText}</p>}
          {inlineEditor && state.account && state.selected ? (
            <MentionEditor
              key={draftKey}
              connection={connection}
              account={state.account}
              thread={state.selected}
              inputRef={mentionInput}
              value={draft}
              tokens={draftMentions}
              disabled={!active}
              allowMentions={inlineCapable && active}
              canMentionAll={allowAllMention}
              openRequest={mentionOpen}
              placeholder={t("main.message", { selectedName })}
              onChange={changeDraft}
              onSend={send}
              onFocus={acknowledgeComposer}
              onEscape={clearReply}
            />
          ) : (
            <textarea
              ref={messageInput}
              aria-label={t("main.message2")}
              onFocus={acknowledgeComposer}
              onClick={acknowledgeComposer}
              onCompositionStart={() => {
                composing.current = true;
              }}
              onCompositionEnd={() => {
                composing.current = false;
              }}
              onBlur={() => {
                composing.current = false;
              }}
              rows={2}
              placeholder={state.selected ? t("main.message", { selectedName }) : t("main.chooseConversation")}
              value={draft}
              disabled={!state.selected || !active}
              onChange={(e) => changeDraft(e.target.value)}
              onKeyDown={(e) => {
                // WebKit can end composition before its confirming Enter.
                // Leave IME keys untouched so candidate selection keeps working.
                if (e.defaultPrevented || composing.current || e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) {
                  return;
                }
                if (e.key === "Escape" && reply) {
                  e.preventDefault();
                  clearReply();
                  return;
                }
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  if (!e.repeat) send();
                }
              }}
            />
          )}
          {mentionProblems[draftKey] && (
            <p className="mention-error" role="alert">
              {richText("main.mentionRestoreFailed", {
                action: (
                  <button
                    onClick={() => {
                      setMentionProblems((values) => ({
                        ...values,
                        [draftKey]: false,
                      }));
                      changeDraft(draft);
                    }}
                  >
                    {t("main.keepOnlyText")}
                  </button>
                ),
              })}
            </p>
          )}
          {allMentionBlocked && (
            <p className="mention-error" role="alert">
              {allMentionProblem(state.selectedGroup, state.selected)}{" "}
              <button
                type="button"
                onClick={() => {
                  const next = removeAllMentions(draft, draftMentions);
                  changeDraft(next.text, next.tokens);
                }}
              >
                {t("main.removeEveryone")}
              </button>{" "}
              <button
                type="button"
                disabled={!active || state.opening}
                onClick={() => {
                  void session.refreshConversations(state.account, false, state.selected ?? undefined).catch(() => {});
                }}
              >
                {t("main.refresh")}
              </button>
            </p>
          )}
          <div className="composer-bottom">
            <div className="composer-tools" role="group" aria-label={t("main.messageActions")}>
              {state.account && !clawBot && state.capabilities.stickers === true && (
                <StickerPicker
                  key={`sticker:${JSON.stringify([state.account, state.selected])}`}
                  connection={connection}
                  account={state.account}
                  enabled={active && !!state.selected && !stickerDraft?.busy}
                  stage={(draft) => {
                    putSticker(draftKey, draft);
                    focusMessage();
                  }}
                />
              )}
              {state.account && (
                <AttachmentPicker
                  key={`attachment:${JSON.stringify([state.account, state.selected])}`}
                  connection={connection}
                  account={state.account}
                  threadId={state.selected}
                  composerRef={composerInput}
                  mediaKinds={Array.isArray(state.capabilities.mediaKinds) ? state.capabilities.mediaKinds : []}
                  capabilities={state.capabilities}
                  focusMessage={focusMessage}
                  enabled={active && !attachments.submission && Array.isArray(state.capabilities.mediaKinds) && state.capabilities.mediaKinds.length > 0}
                />
              )}
              <Button
                icon="mention"
                label={t("main.mentionSomeone")}
                title={
                  !state.selected?.endsWith("@chatroom")
                    ? t("main.mentionsAvailableGroupChats")
                    : !inlineCapable
                      ? t("main.updateHubUseInlineMentions")
                      : t("main.mentionSomeone")
                }
                disabled={!inlineCapable || !active}
                onClick={() => setMentionOpen((value) => value + 1)}
              />
              {state.account && !clawBot && state.capabilities.contactCardSend === true && (
                <ContactCardPicker
                  key={`contact-card:${JSON.stringify([state.account, state.selected])}`}
                  connection={connection}
                  account={state.account}
                  enabled={active && !!state.selected && !contactCardDraft?.busy}
                  stage={(draft) => {
                    putContactCard(draftKey, draft);
                    focusMessage();
                  }}
                />
              )}
              {state.account && state.selected && !clawBot && state.capabilities.locationSend === true && (
                <LocationPinStarter
                  key={`location-pin:${JSON.stringify([state.account, state.selected])}`}
                  connection={connection}
                  account={state.account}
                  threadId={state.selected}
                  enabled={active}
                />
              )}
              {state.account && state.selected && canSendGroupNote(state.capabilities, state.selected) && (
                <GroupNoteStarter
                  key={`group-note:${JSON.stringify([state.account, state.selected])}`}
                  connection={connection}
                  account={state.account}
                  threadId={state.selected}
                  enabled={active}
                />
              )}
            </div>
            {simulator && <span className="composer-hint">{t("main.messagesStaySimulator")}</span>}
            <ComposerHelp label={t("main.keyboardShortcuts")}>
              <span>
                <kbd>Enter</kbd> {t("main.send")}
              </span>
              <span>
                <kbd>Shift</kbd> + <kbd>Enter</kbd> {t("main.newLine")}
              </span>
            </ComposerHelp>
            <button
              className="send-btn"
              disabled={
                !state.selected ||
                (!draft.trim() && !attachments.files.length && !stickerDraft && !contactCardDraft) ||
                !!stickerDraft?.busy ||
                !!contactCardDraft?.busy ||
                replyPlan.blocked ||
                !!attachments.submission ||
                !active ||
                !!pendingQuote.current ||
                replyInvalid ||
                mentionProblems[draftKey] ||
                allMentionBlocked
              }
              onClick={send}
            >
              {t("main.send2")} <Icon name="send" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
