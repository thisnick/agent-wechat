import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";

const visibilityListeners = new WeakMap<Element, (visible: boolean) => void>();
let visibilityObserver: IntersectionObserver | undefined;

export function observeAvatar(
  target: Element,
  listener: (visible: boolean) => void,
): () => void {
  // Also expand nested scroll clips on browsers that support scrollMargin.
  const margins = { rootMargin: "160px 0px", scrollMargin: "160px 0px" };
  const observer = (visibilityObserver ??= new IntersectionObserver(
    (entries) => {
      for (const { target, isIntersecting, intersectionRatio } of entries)
        visibilityListeners.get(target)?.(isIntersecting && intersectionRatio > 0);
    },
    margins,
  ));
  visibilityListeners.set(target, listener);
  observer.observe(target);
  return () => {
    visibilityListeners.delete(target);
    observer.unobserve(target);
  };
}

export function useHubAvatar(
  connection: Pick<Connection, "avatars" | "session">,
  account: string,
  username?: string | null,
) {
  const cache = connection.avatars;
  const opening = useSyncExternalStore(
    connection.session.subscribe,
    () => connection.session.snapshot().opening,
  );
  const [visible, setVisible] = useState(false);
  const element = useRef<HTMLSpanElement>(null);
  const openingWhilePinned = useRef(false);
  const subscribe = useCallback(
    (listener: () => void) => cache.subscribeKey(account, username ?? "", listener),
    [cache, account, username],
  );
  const url = useSyncExternalStore(subscribe, () =>
    cache.get(account, username ?? ""),
  );
  const hasUsername = !!username;
  useEffect(() => {
    if (!hasUsername) {
      setVisible(false);
      return;
    }
    const target = element.current;
    if (target) return observeAvatar(target, setVisible);
  }, [hasUsername]);
  useEffect(() => {
    if (!username || !visible) return;
    openingWhilePinned.current = false;
    return cache.show(account, username);
  }, [cache, account, username, visible]);
  useEffect(() => {
    if (!username || !visible) return;
    // show() already ensures on a new pin; retry only when an existing pin's opening ends.
    if (openingWhilePinned.current && !opening)
      void cache.ensure(account, username, true);
    openingWhilePinned.current = opening;
  }, [cache, account, username, visible, opening]);
  return { element, url };
}
