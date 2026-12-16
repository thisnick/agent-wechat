import { useEffect, useState } from "react";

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
