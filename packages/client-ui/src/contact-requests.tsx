import { useEffect, useState } from "react";
import {
  isNativeTombstone,
  type NativeContactRequest,
  type NativeContactSearch,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";
import { HubAvatar } from "./avatars.tsx";
import type { ContactCardSummary } from "./contact-card-helpers.ts";
import { Icon } from "./ui.tsx";

export type ContactCardTarget = {
  id: string;
  displayName: string;
  nickname?: string | null;
  alias?: string | null;
  groupId?: string | null;
};
export type RequestSelection =
  | { request: NativeContactRequest }
  | { discovery: NativeContactSearch }
  | { contact: ContactCardTarget }
  | { removeContact: { id: string; displayName: string } }
  | { card: { messageId: string; summary: ContactCardSummary } };
export function contactSelectionKey(selection: RequestSelection) {
  return "request" in selection
    ? selection.request.id
    : "discovery" in selection
      ? (selection.discovery.recipientRef ?? selection.discovery.displayName)
      : "contact" in selection
        ? selection.contact.id
        : "card" in selection
          ? `card:${selection.card.messageId}`
          : `remove:${selection.removeContact.id}`;
}
export function useContactRequests(connection: Connection, account: string) {
  const [items, setItems] = useState<NativeContactRequest[]>([]),
    [count, setCount] = useState(0),
    [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const refresh = () => setRevision((n) => n + 1);
  useEffect(() => {
    setItems([]);
    setCount(0);
    setError("");
  }, [connection, account]);
  useEffect(() => {
    const controller = new AbortController();
    void (async () => {
      try {
        const all: NativeContactRequest[] = [];
        let cursor: string | undefined;
        let pages = 0;
        do {
          const page = await connection.session.client.contactRequests(
            account,
            { limit: 200, cursor },
            controller.signal,
          );
          if (controller.signal.aborted) return;
          all.push(
            ...page.items.filter(
              (item): item is NativeContactRequest => !isNativeTombstone(item),
            ),
          );
          cursor = page.nextCursor ?? undefined;
          if (++pages > 50) throw Error(t("contactsUi.tooManyRequests"));
          setCount(page.pendingIncomingCount);
        } while (cursor);
        if (!controller.signal.aborted) {
          setItems(all);
          setError("");
        }
      } catch (e) {
        if (!controller.signal.aborted) setError(readableError(e));
      }
    })();
    return () => controller.abort();
  }, [connection, account, revision]);
  useEffect(() => {
    const off = connection.session.onEvent((event, a) => {
      if (
        a === account &&
        ["friend_request.updated", "contact.updated"].includes(event.kind)
      )
        refresh();
    });
    const gap = connection.session.onEventGap((a) => {
      if (a === account) refresh();
    });
    return () => {
      off();
      gap();
    };
  }, [connection, account]);
  return { items, count, error, refresh };
}
export function requestLabel(request: NativeContactRequest) {
  return request.isContact
    ? t("contactsUi.saved")
    : request.direction === "outgoing"
      ? t("contactsUi.sent")
      : t("contactsUi.incoming");
}
export function requestAction(request: NativeContactRequest) {
  return request.isContact
    ? t("contactsUi.details")
    : request.actionable
      ? t("contactsUi.review")
      : t("contactsUi.view");
}
export function FriendRequests({
  connection,
  account,
  requests,
  review,
  back,
}: {
  connection: Connection;
  account: string;
  back: () => void;
  requests: ReturnType<typeof useContactRequests>;
  review: (selection: RequestSelection) => void;
}) {
  const [direction, setDirection] = useState("all");
  return (
    <main className="workspace friend-requests">
      <header>
        <button className="back-btn" onClick={back} aria-label={t("main.back")}>
          <Icon name="back" />
        </button>
        <h2>{t("contactsUi.requests")}</h2>
        <p>{t("contactsUi.needsReview", { count: requests.count })}</p>
      </header>
      <div className="omni-scopes">
        {(["all", "incoming", "outgoing"] as const).map((d) => (
          <button
            key={d}
            aria-pressed={direction === d}
            onClick={() => setDirection(d)}
          >
            {t(`contactsUi.${d === "outgoing" ? "sent" : d}`)}
          </button>
        ))}
      </div>
      {requests.error && (
        <p role="alert">
          {requests.error}{" "}
          <button onClick={requests.refresh}>{t("main.refresh")}</button>
        </p>
      )}
      {requests.items
        .filter((r) => direction === "all" || r.direction === direction)
        .map((r) => (
          <div className="omni-result" key={r.id}>
            <HubAvatar
              connection={connection}
              account={account}
              username={r.peerId}
              name={r.displayName}
            />
            <button
              className="omni-result-name"
              onClick={() => review({ request: r })}
            >
              <strong>{r.displayName}</strong>
              <span>
                {requestLabel(r)} ·{" "}
                {new Date(r.updatedAt * 1000).toLocaleString()}
              </span>
              <span>{r.message}</span>
            </button>
            <button
              className="omni-action"
              onClick={() => review({ request: r })}
            >
              {requestAction(r)}
            </button>
          </div>
        ))}
      {!requests.items.length && !requests.error && (
        <p>{t("contactsUi.noRequests")}</p>
      )}
    </main>
  );
}
