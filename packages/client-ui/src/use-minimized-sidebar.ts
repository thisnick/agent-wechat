import { useEffect, useRef, useState } from "react";
import { router } from "./router.ts";
import type { Route, ViewRoute } from "./routes.ts";

/** Manages the Minimized Groups drill-in sidebar state and navigation helpers. */
export function useMinimizedSidebar({
  view,
  section,
  account,
  connection,
  here,
  listRoute,
}: {
  view: ViewRoute;
  section: "chats" | "contacts";
  account: string | null;
  connection: unknown;
  here: { server: string; account: string };
  listRoute: Route;
}) {
  const [minimizedSidebar, setMinimizedSidebar] = useState(false);
  const minimizedRoute: Route = { name: "minimized-chats", ...here };
  const lastScope = useRef({ account, connection });

  useEffect(() => {
    const scopeChanged = lastScope.current.account !== account || lastScope.current.connection !== connection;
    lastScope.current = { account, connection };
    if (view.name === "minimized-chats") setMinimizedSidebar(true);
    else if (scopeChanged || view.name === "chats" || view.name === "contacts" || view.name === "friend-requests") setMinimizedSidebar(false);
  }, [account, connection, view.name]);

  const showMinimized = section === "chats" && (view.name === "minimized-chats" || minimizedSidebar);

  return {
    showMinimized,
    minimizedRoute,
    open: () => {
      setMinimizedSidebar(true);
      router.push(minimizedRoute);
    },
    close: () => {
      setMinimizedSidebar(false);
      if (view.name === "minimized-chats") router.up(listRoute);
    },
    openChats: () => {
      setMinimizedSidebar(false);
      router.push(listRoute);
    },
    setFromSelect: (fromMinimized: boolean) => {
      setMinimizedSidebar(fromMinimized);
    },
  };
}
