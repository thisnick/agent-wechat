import type { NativeMessage, NativeThread } from "@agent-wechat/shared";
import type { Dispatch, RefObject, SetStateAction } from "react";
import type { AttachmentDraft } from "./attachment-drafts.ts";
import type { CallController } from "./calls/call-controller.ts";
import { CallInlineBanners } from "./calls/call-workspace.tsx";
import { ChatBanners } from "./chat-banners.tsx";
import { ChatComposer } from "./chat-composer.tsx";
import { ChatHeader } from "./chat-header.tsx";
import type { Connection } from "./connection.ts";
import type { ContactCardDraft, ShareCardTarget } from "./contact-card-helpers.ts";
import { FriendRequests, type ContactCardTarget, type RequestSelection, type useContactRequests } from "./contact-requests.tsx";
import { Details } from "./conversation-details.tsx";
import { ConversationMessages } from "./conversation-messages.tsx";
import { ConversationNavigation } from "./conversation-navigation.tsx";
import type { StickerDraft } from "./stickers.tsx";
import { ForwardContext } from "./forward-context.ts";
import { t } from "./i18n.ts";
import type { MentionToken } from "./mentions.ts";
import type { useMessageSelection } from "./message-selection.ts";
import { MomentsWorkspace } from "./moments/moments-workspace.tsx";
import { PhotoViewer } from "./photo-viewer.tsx";
import { ReplyContext } from "./reply-context.ts";
import { canReply } from "./reply.ts";
import { RouteMessage } from "./route-message.tsx";
import { router } from "./router.ts";
import type { ChatsRoute, Route, ViewRoute } from "./routes.ts";
import type { Account, HubSession, SessionState } from "./session.ts";
import { SimulatorTools } from "./simulator-tools.tsx";

export type ShellWorkspaceProps = {
  connection: Connection;
  session: HubSession;
  state: SessionState;
  account: Account | undefined;
  simulator: boolean;
  here: { server: string; account: string };
  listRoute: Route;
  chatRoute: (thread: string) => Route;
  route: ChatsRoute;
  view: ViewRoute;
  details: boolean;
  selectedName: string;
  selectedThread: NativeThread | undefined;
  name: (id: string) => string;
  select: (id: string, mode?: "push" | "replace", keepInfo?: boolean) => void;
  requests: ReturnType<typeof useContactRequests>;
  setRequestSelection: (selection: RequestSelection | null) => void;
  openContactCard: (contact: ContactCardTarget) => void;
  openMessageSenderCard: (senderId: string, groupId?: string) => void;
  setShareCardTarget: (target: ShareCardTarget | null) => void;
  callController: CallController | null;
  callSplitActive: boolean;
  closeCallSplitChat: () => void;
  setGroupCallPicker: (picker: { groupId: string; groupName: string; callType: "voice" | "video" } | null) => void;
  find: boolean;
  setFind: (open: boolean) => void;
  inChat: string;
  setInChat: (query: string) => void;
  localHubBanner: string | null;
  setFocusTroubleshoot: (focus: boolean) => void;
  shownNotice: string;
  dismissNotice: () => void;
  routeThread: string | null;
  leftGroup: boolean;
  switchAccount: (replace?: boolean) => void;
  fallBack: (text: string | null, to: Route) => void;
  simBody: string;
  setSimBody: (body: string) => void;
  simStatus: string;
  setSimStatus: (status: string) => void;
  active: boolean;
  forwardEnabled: boolean;
  downloadEnabled: boolean;
  msgSelection: ReturnType<typeof useMessageSelection>;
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
  reply: NativeMessage | undefined;
  replyInvalid: boolean;
  pendingQuote: RefObject<{ messageId: string; serverId: string } | undefined>;
  quoteRestoring: boolean;
  setQuoteRestoring: (restoring: boolean) => void;
  setReplyDrafts: (updater: (replies: Record<string, NativeMessage>) => Record<string, NativeMessage>) => void;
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
};

/** Dispatches the primary workspace area for Moments, Friend Requests, and Conversations. */
export function ShellWorkspace(props: ShellWorkspaceProps) {
  const {
    connection,
    session,
    state,
    account,
    simulator,
    here,
    listRoute,
    chatRoute,
    route,
    view,
    details,
    selectedName,
    selectedThread,
    name,
    select,
    requests,
    setRequestSelection,
    openContactCard,
    openMessageSenderCard,
    setShareCardTarget,
    callController,
    callSplitActive,
    closeCallSplitChat,
    setGroupCallPicker,
    find,
    setFind,
    inChat,
    setInChat,
    localHubBanner,
    setFocusTroubleshoot,
    shownNotice,
    dismissNotice,
    routeThread,
    leftGroup,
    switchAccount,
    fallBack,
    simBody,
    setSimBody,
    simStatus,
    setSimStatus,
    active,
    forwardEnabled,
    downloadEnabled,
    msgSelection,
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
    setQuoteRestoring,
    setReplyDrafts,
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
  } = props;

  if (view.name === "moments" || view.name === "moment-album" || view.name === "moment-detail") {
    return (
      <MomentsWorkspace
        connection={connection}
        state={state}
        account={account}
        here={here}
        view={view}
        onOpenChat={(threadId) => select(threadId, "push", false)}
      />
    );
  }

  if (view.name === "friend-requests") {
    return (
      <FriendRequests
        connection={connection}
        account={state.account!}
        requests={requests}
        review={setRequestSelection}
        back={() => router.push({ name: "contacts", ...here })}
      />
    );
  }

  return (
    <main className="workspace">
      <ChatHeader
        connection={connection}
        state={state}
        account={account}
        here={here}
        listRoute={listRoute}
        chatRoute={chatRoute}
        view={view}
        details={details}
        selectedName={selectedName}
        name={name}
        callController={callController}
        callSplitActive={callSplitActive}
        closeCallSplitChat={closeCallSplitChat}
        setGroupCallPicker={setGroupCallPicker}
        find={find}
        setFind={setFind}
        inChat={inChat}
        setInChat={setInChat}
      />
      {callController && state.account && (
        <CallInlineBanners connection={connection} account={state.account} controller={callController} selectedThreadId={state.selected} resolveName={name} />
      )}
      <ChatBanners
        session={session}
        state={state}
        account={account}
        here={here}
        localHubBanner={localHubBanner}
        setFocusTroubleshoot={setFocusTroubleshoot}
        shownNotice={shownNotice}
        dismissNotice={dismissNotice}
        routeThread={routeThread}
        leftGroup={leftGroup}
        switchAccount={switchAccount}
      />
      {simulator && <SimulatorTools state={state} simBody={simBody} setSimBody={setSimBody} simStatus={simStatus} setSimStatus={setSimStatus} />}
      <ConversationNavigation key={`${state.account}:${state.selected}`} session={session} closeSearch={() => setInChat("")}>
        <ReplyContext.Provider
          value={{
            enabled: active && state.capabilities.quotedTextSend === true,
            reply(message) {
              if (message.accountId !== state.account || message.threadId !== state.selected || !canReply(message)) return;
              pendingQuote.current = undefined;
              setQuoteRestoring(false);
              setReplyDrafts((replies) => ({
                ...replies,
                [draftKey]: message,
              }));
              focusMessage();
            },
          }}
        >
          <ForwardContext.Provider
            value={{
              enabled: forwardEnabled,
              downloadEnabled,
              selecting: msgSelection.selectingForThread,
              selectedIds: msgSelection.selectedIds,
              canSelect: msgSelection.canSelect,
              forwardOne: msgSelection.forwardOne,
              startSelect: msgSelection.startSelect,
              toggleSelect: msgSelection.toggleSelect,
            }}
          >
            <PhotoViewer
              connection={connection}
              route={{
                id: route.name === "media" ? route.message : null,
                open: (message) => state.selected && router.push({ name: "media", ...here, thread: state.selected, message }),
                move: (message) => state.selected && router.replace({ name: "media", ...here, thread: state.selected, message }),
                close: () => state.selected && router.up(chatRoute(state.selected)),
                showMessage: (message) => state.selected && router.replace({ name: "message", ...here, thread: state.selected, message }),
                missing: () => state.selected && fallBack(t("main.photoOrVideoNotAvailable"), chatRoute(state.selected)),
              }}
            >
              {view.name === "message" && state.account && state.selected === view.thread && (
                <RouteMessage
                  session={session}
                  account={state.account}
                  thread={view.thread}
                  message={view.message}
                  missing={() => fallBack(t("main.messageNotInChat"), chatRoute(view.thread))}
                />
              )}
              <div className="body-row">
                <section className="conversation" aria-label={t("main.conversation")}>
                  <ConversationMessages
                    connection={connection}
                    session={session}
                    state={state}
                    account={account}
                    view={view}
                    find={find}
                    inChat={inChat}
                    setInChat={setInChat}
                    name={name}
                    selectedThread={selectedThread}
                    msgSelection={msgSelection}
                    openMessageSenderCard={openMessageSenderCard}
                    setRequestSelection={setRequestSelection}
                  />
                  <ChatComposer
                    connection={connection}
                    session={session}
                    state={state}
                    simulator={simulator}
                    active={active}
                    selectedName={selectedName}
                    name={name}
                    msgSelection={msgSelection}
                    forwardEnabled={forwardEnabled}
                    downloadEnabled={downloadEnabled}
                    composerInput={composerInput}
                    messageInput={messageInput}
                    mentionInput={mentionInput}
                    composing={composing}
                    focusMessage={focusMessage}
                    draftKey={draftKey}
                    draft={draft}
                    changeDraft={changeDraft}
                    send={send}
                    acknowledgeComposer={acknowledgeComposer}
                    stickerDraft={stickerDraft}
                    putSticker={putSticker}
                    contactCardDraft={contactCardDraft}
                    putContactCard={putContactCard}
                    reply={reply}
                    replyInvalid={replyInvalid}
                    pendingQuote={pendingQuote}
                    quoteRestoring={quoteRestoring}
                    clearReply={clearReply}
                    attachments={attachments}
                    attachmentSendError={attachmentSendError}
                    inlineEditor={inlineEditor}
                    inlineCapable={inlineCapable}
                    draftMentions={draftMentions}
                    allowAllMention={allowAllMention}
                    allMentionBlocked={allMentionBlocked}
                    mentionOpen={mentionOpen}
                    setMentionOpen={setMentionOpen}
                    mentionProblems={mentionProblems}
                    setMentionProblems={setMentionProblems}
                  />
                </section>
                {details && state.selected && (
                  <Details
                    key={`${state.account}:${state.selected}`}
                    connection={connection}
                    threadId={state.selected}
                    name={selectedName}
                    onShareCard={(target) => setShareCardTarget(target)}
                    onOpenContact={openContactCard}
                    onOpenGroupCallPicker={(callType) =>
                      setGroupCallPicker({
                        groupId: state.selected!,
                        groupName: selectedName,
                        callType,
                      })
                    }
                  />
                )}
              </div>
            </PhotoViewer>
          </ForwardContext.Provider>
        </ReplyContext.Provider>
      </ConversationNavigation>
    </main>
  );
}
