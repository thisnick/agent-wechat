import type { Dispatch, MutableRefObject, RefObject, SetStateAction } from "react";
import type { NativeThread, QuoteSendReference } from "@agent-wechat/shared";
import type { AttachmentDraft } from "./attachment-drafts.ts";
import { CallInlineBanners } from "./calls/call-workspace.tsx";
import type { CallController } from "./calls/call-controller.ts";
import { ChatBanners } from "./chat-banners.tsx";
import { ChatComposer } from "./chat-composer.tsx";
import { ChatHeader } from "./chat-header.tsx";
import { canQuoteMediaCapability, canQuotePartialTextCapability, canQuoteTextCapability } from "./composer-reply.ts";
import type { Connection } from "./connection.ts";
import type { ContactCardDraft } from "./contact-card-helpers.ts";
import type { StickerDraft } from "./stickers.tsx";
import { ContactLabelsView } from "./contact-labels-view.tsx";
import type { useContactLabels } from "./contact-labels-queries.ts";
import { FriendRequests, type ContactCardTarget, type RequestSelection, type useContactRequests } from "./contact-requests.tsx";
import { Details } from "./conversation-details.tsx";
import { ConversationMessages } from "./conversation-messages.tsx";
import { ConversationNavigation } from "./conversation-navigation.tsx";
import { FavoritesWorkspace } from "./favorites/favorites-workspace.tsx";
import type { FavoritesState } from "./favorites/use-favorites.ts";
import { OfficialAccountsWorkspace } from "./official-accounts/official-accounts-workspace.tsx";
import type { OfficialAccountsState } from "./official-accounts/use-official-accounts.ts";
import { ForwardContext } from "./forward-context.ts";
import { GroupPinBanner } from "./group-pin-banner.tsx";
import { GroupPinsProvider } from "./group-pins-context.tsx";
import { t } from "./i18n.ts";
import { MeWorkspace } from "./me/me-workspace.tsx";
import type { MentionToken } from "./mentions.ts";
import type { useMessageSelection } from "./message-selection.ts";
import { MomentsWorkspace } from "./moments/moments-workspace.tsx";
import type { MomentFeedStatusHandle } from "./moments/use-moment-feed-status.ts";
import type { MomentNoticesHandle } from "./moments/use-moment-notices.ts";
import { PhotoViewer } from "./photo-viewer.tsx";
import { canReply } from "./reply.ts";
import { ReplyContext } from "./reply-context.ts";
import type { ReplyDraft } from "./selection-quote.ts";
import { RouteMessage, routeMessageTarget } from "./route-message.tsx";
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
  routeThread: string | null;
  selectedThread: NativeThread | undefined;
  selectedName: string;
  name: (id: string) => string;
  select: (id: string, history?: "push" | "replace", open?: boolean, keepMinimized?: boolean) => void;
  active: boolean;
  leftGroup: boolean;
  localHubBanner: string | null;
  setFocusTroubleshoot: (focus: boolean) => void;
  shownNotice: string;
  dismissNotice: () => void;
  fallBack: (text: string | null, to: Route) => void;
  switchAccount: (replace?: boolean) => void;
  requests: ReturnType<typeof useContactRequests>;
  setRequestSelection: (selection: RequestSelection | null) => void;
  favorites: FavoritesState;
  officialAccounts: OfficialAccountsState;
  mobileOfficialFeedOpen: boolean;
  onCloseMobileOfficialFeed: () => void;
  momentNotices: MomentNoticesHandle;
  momentFeedStatus: MomentFeedStatusHandle;
  momentsFeedReloadToken?: number;
  contactLabels: ReturnType<typeof useContactLabels>;
  callController: CallController | null;
  callSplitActive: boolean;
  closeCallSplitChat: () => void;
  setGroupCallPicker: (picker: { groupId: string; groupName: string; callType: "voice" | "video" } | null) => void;
  find: boolean;
  setFind: (find: boolean) => void;
  inChat: string;
  setInChat: (value: string) => void;
  simBody: string;
  setSimBody: (value: string) => void;
  simStatus: string;
  setSimStatus: (value: string) => void;
  forwardEnabled: boolean;
  downloadEnabled: boolean;
  recallEnabled?: boolean;
  msgSelection: ReturnType<typeof useMessageSelection>;
  composerInput: RefObject<HTMLDivElement | null>;
  messageInput: RefObject<HTMLTextAreaElement | null>;
  mentionInput: RefObject<HTMLDivElement | null>;
  composing: MutableRefObject<boolean>;
  focusMessage: () => void;
  draftKey: string;
  draft: string;
  changeDraft: (text: string, tokens?: MentionToken[]) => void;
  send: () => void;
  acknowledgeComposer: () => void;
  stickerDraft: StickerDraft | undefined;
  putSticker: (key: string, draft: StickerDraft | undefined) => void;
  contactCardDraft: ContactCardDraft | undefined;
  putContactCard: (key: string, draft: ContactCardDraft | undefined) => void;
  reply: ReplyDraft | undefined;
  replyInvalid: boolean;
  setReplyDrafts: Dispatch<SetStateAction<Record<string, ReplyDraft>>>;
  pendingQuote: MutableRefObject<QuoteSendReference | undefined>;
  quoteRestoring: boolean;
  setQuoteRestoring: (value: boolean) => void;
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
  openContactCard: (contact: ContactCardTarget) => void;
  openMessageSenderCard: (senderId: string, groupId?: string) => void;
  desktopMessageAttempt?: number;
  desktopReminderMessageHash?: string | null;
};

/** Main right-hand workspace dispatcher for Friends Requests, Favorites, and Chats. */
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
    routeThread,
    selectedThread,
    selectedName,
    name,
    select,
    active,
    leftGroup,
    localHubBanner,
    setFocusTroubleshoot,
    shownNotice,
    dismissNotice,
    fallBack,
    switchAccount,
    requests,
    setRequestSelection,
    favorites,
    officialAccounts,
    mobileOfficialFeedOpen,
    onCloseMobileOfficialFeed,
    momentNotices,
    momentFeedStatus,
    momentsFeedReloadToken,
    contactLabels,
    callController,
    callSplitActive,
    closeCallSplitChat,
    setGroupCallPicker,
    find,
    setFind,
    inChat,
    setInChat,
    simBody,
    setSimBody,
    simStatus,
    setSimStatus,
    forwardEnabled,
    downloadEnabled,
    recallEnabled = false,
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
    setReplyDrafts,
    pendingQuote,
    quoteRestoring,
    setQuoteRestoring,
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
    openContactCard,
    openMessageSenderCard,
    desktopMessageAttempt = 0,
    desktopReminderMessageHash = null,
  } = props;

  if (view.name === "me" && state.account) {
    return <MeWorkspace connection={connection} state={state} account={account} here={here} />;
  }

  if (view.name === "moments" || view.name === "moment-album" || view.name === "moment-notices" || view.name === "moment-detail") {
    return (
      <MomentsWorkspace
        connection={connection}
        state={state}
        account={account}
        here={here}
        view={view}
        notices={momentNotices}
        feedStatus={momentFeedStatus}
        feedReloadToken={momentsFeedReloadToken}
        onOpenChat={(threadId) => select(threadId, "push", false)}
      />
    );
  }

  if (view.name === "contact-labels" && state.account) {
    return (
      <ContactLabelsView
        connection={connection}
        account={state.account}
        contacts={state.contacts}
        labelsState={contactLabels}
        onOpenContact={openContactCard}
        back={() => router.push({ name: "contacts", ...here })}
      />
    );
  }

  if (view.name === "friend-requests" && state.account) {
    return (
      <FriendRequests
        connection={connection}
        account={state.account}
        requests={requests}
        review={setRequestSelection}
        back={() => router.push({ name: "contacts", ...here })}
      />
    );
  }

  if (view.name === "favorites" || view.name === "favorite" || view.name === "favorite-new") {
    return <FavoritesWorkspace connection={connection} here={here} view={view} favorites={favorites} />;
  }

  if (view.name === "official-accounts" || view.name === "official-account") {
    return (
      <OfficialAccountsWorkspace
        connection={connection}
        here={here}
        view={view}
        officialAccounts={officialAccounts}
        mobileFeedOpen={mobileOfficialFeedOpen}
        onCloseMobileFeed={onCloseMobileOfficialFeed}
        onOpenChat={(threadId) => select(threadId, "push", false)}
      />
    );
  }

  const activeRouteMessage = routeMessageTarget(route, view, state);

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
        minimized={selectedThread?.folded === true}
        name={name}
        callController={callController}
        callSplitActive={callSplitActive}
        closeCallSplitChat={closeCallSplitChat}
        setGroupCallPicker={setGroupCallPicker}
        onOpenContact={openContactCard}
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
        <GroupPinsProvider
          connection={connection}
          accountId={state.account}
          group={state.selectedGroup}
          connected={state.connected}
          ownUsername={account?.ownUsername}
          detailsOpen={details}
          resolveName={name}
          onOpenDetails={() => {
            if (state.selected) router.push({ name: "info", ...here, thread: state.selected });
          }}
          onCloseDetails={() => {
            const targetThread = view.name === "info" ? view.thread : state.selected;
            if (targetThread) router.up(chatRoute(targetThread));
          }}
        >
          <GroupPinBanner resolveName={name} />
          <ReplyContext.Provider
            value={{
              enabled: active && (canQuoteTextCapability(state.capabilities) || canQuoteMediaCapability(state.capabilities)),
              partialEnabled: active && canQuotePartialTextCapability(state.capabilities),
              reply(message, partial) {
                if (message.accountId !== state.account || message.threadId !== state.selected || !canReply(message)) return;
                pendingQuote.current = undefined;
                setQuoteRestoring(false);
                setReplyDrafts((replies) => ({
                  ...replies,
                  [draftKey]: { message, ...(partial ? { partial } : {}) },
                }));
                focusMessage();
              },
            }}
          >
            <ForwardContext.Provider
              value={{
                enabled: forwardEnabled,
                downloadEnabled,
                recallEnabled,
                selecting: msgSelection.selectingForThread,
                selectedIds: msgSelection.selectedIds,
                canSelect: msgSelection.canSelect,
                forwardOne: msgSelection.forwardOne,
                forwardMany: msgSelection.forwardMany,
                downloadMany: msgSelection.downloadMany,
                startSelect: msgSelection.startSelect,
                startSelectMany: msgSelection.startSelectMany,
                toggleSelect: msgSelection.toggleSelect,
                toggleSelectMany: msgSelection.toggleSelectMany,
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
                {activeRouteMessage && (
                  <RouteMessage
                    session={session}
                    account={activeRouteMessage.account}
                    thread={activeRouteMessage.thread}
                    message={activeRouteMessage.message}
                    attempt={desktopMessageAttempt}
                    paused={activeRouteMessage.paused}
                    missing={() =>
                      fallBack(
                        desktopReminderMessageHash === activeRouteMessage.hash ? t("messageReminders.messageNotFound") : t("main.messageNotInChat"),
                        chatRoute(activeRouteMessage.thread),
                      )
                    }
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
                      recallEnabled={recallEnabled}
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
                      onOpenContact={openContactCard}
                      onOpenGroupCallPicker={(callType) => {
                        const groupId = state.selected;
                        if (!groupId) return;
                        setGroupCallPicker({
                          groupId,
                          groupName: selectedName,
                          callType,
                        });
                      }}
                    />
                  )}
                </div>
              </PhotoViewer>
            </ForwardContext.Provider>
          </ReplyContext.Provider>
        </GroupPinsProvider>
      </ConversationNavigation>
    </main>
  );
}
