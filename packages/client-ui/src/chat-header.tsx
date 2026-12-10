import { t } from "./i18n.ts";
import type { Connection } from "./connection.ts";
import type { Account, SessionState } from "./session.ts";
import { Button } from "./ui.tsx";
import { ConversationAvatar } from "./avatars.tsx";
import { router } from "./router.ts";
import type { Route, ViewRoute } from "./routes.ts";
import { CallHeaderActions } from "./calls/call-entry.tsx";
import type { CallController } from "./calls/call-controller.ts";

/** The open conversation's header: its name, call buttons, find and details, and the find field. */
export function ChatHeader({
  connection,
  state,
  account,
  here,
  listRoute,
  chatRoute,
  view,
  details,
  minimized,
  selectedName,
  name,
  callController,
  callSplitActive,
  closeCallSplitChat,
  setGroupCallPicker,
  find,
  setFind,
  inChat,
  setInChat,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  here: { server: string; account: string };
  listRoute: Route;
  chatRoute: (thread: string) => Route;
  view: ViewRoute;
  details: boolean;
  minimized?: boolean;
  selectedName: string;
  name: (id: string) => string;
  callController: CallController | null;
  callSplitActive: boolean;
  closeCallSplitChat: () => void;
  setGroupCallPicker: (picker: { groupId: string; groupName: string; callType: "voice" | "video" }) => void;
  find: boolean;
  setFind: (find: boolean) => void;
  inChat: string;
  setInChat: (text: string) => void;
}) {
  return (
    <header className="chat-header">
      <Button icon="back" label={t("main.backConversations")} className="back-btn" onClick={() => router.up(listRoute)} />
      {state.selected && state.account && (
        <ConversationAvatar
          connection={connection}
          account={state.account}
          username={state.selected}
          name={selectedName}
          members={state.threads.find((thread) => thread.id === state.selected)?.avatarMembers}
        />
      )}
      <div className="chat-heading">
        {minimized ? (
          <div className="chat-heading-title">
            <h2>{selectedName || "AgentWechat"}</h2>
            <span className="chat-minimized-badge">{t("threadFold.minimizedBadge")}</span>
          </div>
        ) : (
          <h2>{selectedName || "AgentWechat"}</h2>
        )}
        <p>
          {state.selected === "filehelper"
            ? t("main.notesYourself")
            : state.selected
              ? state.selected.endsWith("@chatroom")
                ? t("main.groupConversation")
                : t("main.wechatConversation")
              : t("main.chooseConversation")}
        </p>
      </div>
      <div className="header-actions">
        {callController && !callSplitActive && (
          <CallHeaderActions
            controller={callController}
            threadId={state.selected}
            threadName={selectedName}
            ownUsername={account?.ownUsername}
            resolveName={name}
            onOpenGroupPicker={(callType) =>
              setGroupCallPicker({
                groupId: state.selected!,
                groupName: selectedName,
                callType,
              })
            }
          />
        )}
        <Button
          icon="search"
          label={t("main.findConversation")}
          onClick={() => {
            setFind(!find);
            setInChat("");
          }}
        />
        <Button
          icon="panel"
          label={t("main.conversationDetails")}
          onClick={() =>
            details
              ? router.up(chatRoute(view.name === "info" ? view.thread : state.selected!))
              : state.selected && router.push({ name: "info", ...here, thread: state.selected })
          }
        />
        {callSplitActive && <Button icon="close" label={t("calls.closeChat")} onClick={closeCallSplitChat} />}
      </div>
      {find && (
        <label className="search conversation-search">
          <input
            aria-label={t("main.findChat")}
            placeholder={t("main.findChat2")}
            autoFocus
            maxLength={64}
            value={inChat}
            onChange={(e) => setInChat(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                setInChat("");
                setFind(false);
              }
            }}
          />
        </label>
      )}
    </header>
  );
}
