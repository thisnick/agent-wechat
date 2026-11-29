import { memo, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";
import type { NativeThreadAvatarMember } from "@agent-wechat/shared";
import { Avatar, Icon } from "./ui.tsx";

const visibilityListeners = new WeakMap<Element, (visible: boolean) => void>();
let visibilityObserver: IntersectionObserver | undefined;

function observeAvatar(target: Element, listener: (visible: boolean) => void) {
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

export const ConversationAvatar = memo(function ConversationAvatar({
  connection,
  account,
  username,
  name,
  members,
}: {
  connection: Connection;
  account: string;
  username: string;
  name: string;
  members?: NativeThreadAvatarMember[];
}) {
  if (!username.endsWith("@chatroom"))
    return (
      <span className="conversation-avatar" aria-hidden="true">
        <HubAvatar
          connection={connection}
          account={account}
          username={username}
          name={name}
        />
      </span>
    );
  const faces = (members ?? [])
    .filter(
      (member, index, all) =>
        all.findIndex((other) => other.id === member.id) === index,
    )
    .slice(0, 4);
  if (faces.length === 0)
    return (
      <RoomAvatar connection={connection} account={account} username={username} />
    );

  return (
    <span
      className="conversation-avatar group-avatar has-members"
      aria-hidden="true"
    >
      {faces.map((member) => (
        <HubAvatar
          key={member.id}
          connection={connection}
          account={account}
          username={member.id}
          name={member.displayName}
        />
      ))}
      {faces.length === 1 && (
        <span className="group-avatar-placeholder">
          <Icon name="people" />
        </span>
      )}
    </span>
  );
});

function RoomAvatar({
  connection,
  account,
  username,
}: {
  connection: Connection;
  account: string;
  username: string;
}) {
  const { element, url } = useHubAvatar(connection, account, username);
  return (
    <span
      ref={element}
      className="conversation-avatar group-avatar"
      aria-hidden="true"
    >
      {url ? <img src={url} alt="" /> : <Icon name="people" />}
    </span>
  );
}

export const HubAvatar = memo(function HubAvatar({
  connection,
  account,
  username,
  name,
}: {
  connection: Connection;
  account: string;
  username?: string | null;
  name: string;
}) {
  const { element, url } = useHubAvatar(connection, account, username);
  return <Avatar ref={element} name={name} src={url} />;
});

function useHubAvatar(
  connection: Connection,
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
