import { useEffect, useState } from "react";
import type { HubSession } from "./session.ts";
import { threadBadgeCount } from "./thread-preview.ts";

const NARROW_VIEWPORT_QUERY = "(max-width: 720px)";

export interface ConversationVisibilityInput {
  inChatsSection: boolean;
  mobileConversationOpen: boolean;
  callStageOpen: boolean;
  callSplitActive: boolean;
}

/** Whether the active conversation pane is visible in the viewport (ignoring modal overlays). */
export function isConversationVisible(narrowViewport: boolean, input: ConversationVisibilityInput): boolean {
  return input.inChatsSection && (!narrowViewport || input.mobileConversationOpen) && (!input.callStageOpen || input.callSplitActive);
}

/** Tracks whether the viewport matches the narrow single-pane breakpoint (`<= 720px`). */
export function useNarrowViewport(): boolean {
  const [narrow, setNarrow] = useState(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia(NARROW_VIEWPORT_QUERY).matches : false,
  );
  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    const media = window.matchMedia(NARROW_VIEWPORT_QUERY);
    const update = () => setNarrow(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  return narrow;
}

/** Tracks whether the active conversation pane is currently visible in the viewport. */
export function useConversationVisible(input: ConversationVisibilityInput): boolean {
  const narrow = useNarrowViewport();
  return isConversationVisible(narrow, input);
}

/** Tells the session whether the selected conversation is seen, and clears the unread count a reload left on it once it is. */
export function useSeenConversation(session: Pick<HubSession, "sight" | "snapshot" | "readOnInteraction">, onScreen: boolean): void {
  useEffect(() => {
    const { sight } = session;
    const catchUp = async () => {
      const { account, selected } = session.snapshot();
      if (!account || !selected || sight.leftUnread !== selected || !sight.isSeen()) return;
      const unread = () => {
        const thread = session.snapshot().threads.find((item) => item.id === selected);
        return thread !== undefined && thread.markedUnread !== true && threadBadgeCount(thread) > 0 ? thread : null;
      };
      // Reloading instead would cancel a jump to a message and drop older pages being read.
      // Any write to the profile outdates the read version, so a refused one gets a second try.
      for (let attempt = 0; attempt < 2; attempt++) {
        const latest = unread()?.lastMessage?.id;
        if (!unread() || (latest && !session.snapshot().messages.some((message) => message.id === latest))) break;
        await session.readOnInteraction(account, selected);
      }
      if (sight.leftUnread === selected && !unread()) sight.leftUnread = null;
    };
    const onReturn = () => void catchUp();
    sight.isSeen = () => onScreen && document.visibilityState === "visible" && document.hasFocus();
    onReturn();
    window.addEventListener("focus", onReturn);
    document.addEventListener("visibilitychange", onReturn);
    return () => {
      window.removeEventListener("focus", onReturn);
      document.removeEventListener("visibilitychange", onReturn);
      sight.isSeen = () => false;
    };
  }, [session, onScreen]);
}
