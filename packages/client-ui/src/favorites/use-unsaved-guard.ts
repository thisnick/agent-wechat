import { useEffect, useRef, useState } from "react";
import { router } from "../router.ts";
import type { Route } from "../routes.ts";

/**
 * Shared unsaved-changes leave guard for Favorites note creation and editing.
 * Intercepts `router.push`, `router.up`, `router.back`, browser Back/Forward
 * (`popstate`/`hashchange`), and tab/window close (`beforeunload`) until the user
 * confirms discarding or an intentional save/leave runs via `runWithoutGuard`.
 */
export function useUnsavedLeaveGuard({ dirty, busy, isAllowedRoute }: { dirty: boolean; busy: boolean; isAllowedRoute?: (route: Route | null) => boolean }) {
  const [pendingDiscard, setPendingDiscard] = useState<(() => void) | null>(null);
  const bypassGuardRef = useRef(false);
  const allowRef = useRef(isAllowedRoute);
  allowRef.current = isAllowedRoute;

  useEffect(() => {
    if (!dirty) return;
    const unregister = router.guard((route, proceed) => {
      if (bypassGuardRef.current || route?.name === "settings" || allowRef.current?.(route)) {
        return false;
      }
      setPendingDiscard(() => proceed);
      return true;
    });
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      if (bypassGuardRef.current) return;
      event.preventDefault();
      event.returnValue = "";
    };
    if (typeof window !== "undefined") {
      window.addEventListener("beforeunload", onBeforeUnload);
    }
    return () => {
      unregister();
      if (typeof window !== "undefined") {
        window.removeEventListener("beforeunload", onBeforeUnload);
      }
    };
  }, [dirty]);

  function runWithoutGuard(action: () => void) {
    bypassGuardRef.current = true;
    try {
      action();
    } finally {
      bypassGuardRef.current = false;
    }
  }

  function requestLeave(action: () => void) {
    if (busy) return;
    if (!dirty) {
      action();
      return;
    }
    setPendingDiscard(() => action);
  }

  function confirmDiscard() {
    if (!pendingDiscard) return;
    const action = pendingDiscard;
    setPendingDiscard(null);
    runWithoutGuard(action);
  }

  function cancelDiscard() {
    setPendingDiscard(null);
  }

  return {
    pendingDiscard,
    runWithoutGuard,
    requestLeave,
    confirmDiscard,
    cancelDiscard,
  };
}
