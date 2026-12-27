import {
  NativeWeChatClient,
  type NativeAuthContext,
  type NativeCallWebSocketFactory,
  type NativeIdentity,
  type NativeOperation,
  type NativeMessage,
  type NativeStatus,
} from "@agent-wechat/shared";
import { BrowserCache } from "./browser-cache.ts";
import { HubSession, type Account, type PendingSend } from "./session.ts";
import { LoginAttempt, type SavedLogin } from "./login-attempt.ts";
import { MediaOutbox, validPendingMediaBatch, type PendingMedia } from "./media-outbox.ts";
import { AttachmentDrafts } from "./attachment-drafts.ts";
import { AvatarCache } from "./avatar-cache.ts";
import { clearCardAvatars, closeCardAvatars, invalidateCardAvatar } from "./card-avatar-cache.ts";
import { ContactRemarkImageCache } from "./contact-remark-image.ts";
import { MediaInbox } from "./media-inbox.ts";
import { FavoriteMediaStore } from "./favorites/favorite-media-store.ts";
import { OwnCoverCache } from "./me/own-cover-cache.ts";
import { MomentMediaCache } from "./moments/moment-media-cache.ts";
import { MessageRecall } from "./message-recall.ts";
import { applyTranscriptPatch, applyTranslationPatch } from "./message-patch.ts";
import { MessageReadingStore } from "./message-reading.ts";
import { MessageRemindersStore, REMINDER_NOTIFICATION_THREADS } from "./message-reminders-helpers.ts";
import { GroupMutations, validGroupReceipt } from "./group-creation.ts";
import { ThreadFolding } from "./thread-folding.ts";
import { ThreadPinning, ThreadMuting } from "./thread-pinning.ts";
import { ThreadUnread } from "./thread-unread.ts";
import { validQuoteReference } from "./reply.ts";
import { validMentionReceipt } from "./mentions.ts";
import { previewFetch, previewMediaUrl, previewWebSocketFactory } from "./preview-transport.ts";
import { BrowserCallTransport, CallController } from "./calls/call-controller.ts";
import type { CallSessionTransport } from "./calls/media-backend.ts";

export type ConnectOptions = {
  webSocketFactory?: NativeCallWebSocketFactory;
  callTransportFactory?: (account: string, client: NativeWeChatClient) => CallSessionTransport;
  callsDisabled?: boolean;
  mediaStreamUrl?: (relativePath: string) => string;
};

export type Connection = {
  desktopId?: string;
  desktopMediaStreamBaseUrl?: string;
  session: HubSession;
  cache: BrowserCache;
  clearCache: (account: string) => Promise<void>;
  simulator: boolean;
  endpoint: string;
  /** Resolve a relative `/v1/...` media stream or download URL (preserving multi-hub preview proxy prefixes when active). */
  mediaStreamUrl?: (relativePath: string) => string;
  /** The hub's stable identity; the first segment of every route. */
  serverId: string;
  /** Daemon version and build target reported by `/v1/status`. */
  hubVersion?: NativeIdentity;
  /** Active bearer token capabilities reported by `/v1/status`, when supported by the hub. */
  auth?: NativeAuthContext;
  loginAttempt: (account: string) => LoginAttempt;
  mediaOutbox: (account: string) => MediaOutbox;
  attachmentDrafts: AttachmentDrafts;
  close: () => void;
  avatars: AvatarCache;
  contactRemarkImages: ContactRemarkImageCache;
  incomingMedia: MediaInbox;
  favoriteMedia: FavoriteMediaStore;
  momentMedia: MomentMediaCache;
  ownCover: OwnCoverCache;
  messageReading: MessageReadingStore;
  messageReminders: MessageRemindersStore;
  messageRecall: (message: NativeMessage) => MessageRecall;
  logout: (account: string) => Promise<NativeOperation>;
  clearLogout: (account: string) => void;
  groupCreation: (account: string, target?: string) => GroupMutations;
  threadPinning: (account: string, target: string) => ThreadPinning;
  threadMuting: (account: string, target: string) => ThreadMuting;
  threadFolding: (account: string, target: string) => ThreadFolding;
  threadUnread: (account: string, target: string) => ThreadUnread;
  calls: (account: string) => CallController;
};
export async function connect(
  endpoint: string,
  token: string,
  simulator = false,
  transport: typeof fetch = globalThis.fetch.bind(globalThis),
  initialStatus?: NativeStatus,
  options?: ConnectOptions,
): Promise<Connection> {
  let cache: BrowserCache | undefined;
  const client = new NativeWeChatClient({
    baseUrl: endpoint,
    token,
    fetch: async (input, init) => {
      if (init?.method && !["GET", "HEAD"].includes(init.method)) await cache?.flush();
      return transport(input, init);
    },
  });
  const status = initialStatus ?? (await client.status());
  if (simulator && status.version.backend !== "simulator") throw new Error("Expected a simulator");
  let preferences: Storage | undefined;
  try {
    preferences = globalThis.localStorage;
  } catch {}
  let tabStorage: Storage | undefined;
  try {
    tabStorage = globalThis.sessionStorage;
  } catch {}
  cache = new BrowserCache(client.baseUrl.origin, status.serverId, {
    storage: preferences,
    tabStorage,
  });
  const persistent = cache;
  const accounts = await client.accounts();
  await persistent.primeRecovery(accounts.items.flatMap((item) => (typeof item.id === "string" ? [item.id] : [])));
  const storage = (account: string) => ({
    getItem(key: string): string | null {
      const value = persistent.readState<string>(account, key);
      if (typeof value === "string") return value;
      if (persistent.removedState(account, key)) return null;
      try {
        return globalThis.sessionStorage.getItem(key);
      } catch {
        return null;
      }
    },
    setItem(key: string, value: string) {
      persistent.writeState(account, key, value);
      try {
        globalThis.sessionStorage.setItem(key, value);
      } catch {}
    },
    removeItem(key: string) {
      persistent.writeState(account, key, null);
      try {
        globalThis.sessionStorage.removeItem(key);
      } catch {}
    },
  });
  /**
   * The sends as the cache has them, or `undefined` for one it failed to save. Only the
   * others are written: another tab may have changed the sends this tab didn't.
   */
  const savedSends = new Map<string, Map<string, PendingSend | undefined>>();
  const prefix = `agentwechat-receipts:${status.serverId}:`;
  const session = new HubSession(
    client,
    {
      read(account) {
        try {
          let legacy: unknown = [];
          try {
            legacy = JSON.parse(globalThis.sessionStorage?.getItem(prefix + account) ?? "[]");
          } catch {}
          const saved = persistent.states<PendingSend>(account, "send:");
          savedSends.set(account, new Map(saved.map((send) => [send.key, send])));
          const parsed = [...(Array.isArray(legacy) ? legacy : []).filter((item) => !persistent.removedState(account, `send:${item?.key}`)), ...saved];
          const unique = [...new Map(parsed.filter((item) => item && typeof item.key === "string").map((item) => [item.key, item])).values()];
          return Array.isArray(unique)
            ? unique
                .filter(
                  (s: PendingSend) =>
                    typeof s.key === "string" &&
                    typeof s.text === "string" &&
                    typeof s.threadId === "string" &&
                    (s.dismissed === undefined || typeof s.dismissed === "boolean") &&
                    (s.failed === undefined || typeof s.failed === "boolean") &&
                    (s.retrySubmission === undefined || typeof s.retrySubmission === "boolean") &&
                    (s.quote === undefined || validQuoteReference(s.quote)) &&
                    (s.mentions === undefined || (s.threadId.endsWith("@chatroom") && validMentionReceipt(s.text, s.mentions))),
                )
                .slice(-50)
            : [];
        } catch {
          return [];
        }
      },
      write(account, sends) {
        const keys = new Set(sends.map((send) => send.key));
        const saved = savedSends.get(account);
        const save = (key: string, send: PendingSend | null) =>
          persistent.writeState(account, `send:${key}`, send, "receipts", () => savedSends.get(account)?.set(key, undefined));
        for (const key of saved?.keys() ?? []) if (!keys.has(key)) save(key, null);
        for (const send of sends) if (saved?.get(send.key) !== send) save(send.key, send);
        savedSends.set(account, new Map(sends.map((send) => [send.key, send])));
        try {
          globalThis.sessionStorage.setItem(prefix + account, JSON.stringify(sends.slice(-50)));
        } catch {
          /* Storage can be disabled. */
        }
      },
    },
    persistent,
    Date.now,
    accounts.items.filter((item) => typeof item.id === "string") as Account[],
  );
  const resume = () => {
    if (typeof document !== "undefined" && document.visibilityState === "visible") void session.reconcile();
  };
  globalThis.addEventListener?.("focus", resume);
  globalThis.document?.addEventListener("visibilitychange", resume);
  const logins = new Map<string, SavedLogin>();
  const media = new Map<string, MediaOutbox>();
  const attachmentDrafts = new AttachmentDrafts();
  const avatars = new AvatarCache(client, Date.now, () => !session.snapshot().opening, persistent);
  const contactRemarkImages = new ContactRemarkImageCache(client, { persistent });
  const incomingMedia = new MediaInbox(client, persistent);
  const favoriteMedia = new FavoriteMediaStore(client);
  const momentMedia = new MomentMediaCache(client);
  const ownCover = new OwnCoverCache(client, { persistent });
  const messageReading = new MessageReadingStore(client, {
    onTranscript(account, messageId, transcript) {
      session.patchMessage(account, messageId, (message) => applyTranscriptPatch(message, transcript));
    },
    onTranslation(account, messageId, translation) {
      session.patchMessage(account, messageId, (message) => applyTranslationPatch(message, translation));
    },
  });
  const stopReadingReconcile = session.subscribe(() => {
    if (messageReading.hasOverrides()) messageReading.reconcileMessages(session.snapshot().messages);
  });
  const messageReminders = new MessageRemindersStore(client);
  const stopCache = persistent.onInvalidated((account) => {
    session.invalidateLocalCache(account);
    incomingMedia.clear(account);
    favoriteMedia.clear(account);
    momentMedia.clear(account);
    ownCover.clear(account);
    messageReading.clearAccount(account);
    messageReminders.clearAccount(account);
    contactRemarkImages.clear(account);
    avatars.clear(account);
    clearCardAvatars(client, account);
  });
  const recalls = new Map<string, MessageRecall>();
  const stopSettings = session.onAccountSettings((account) => incomingMedia.refreshAccount(account));
  const stopMedia = session.onMediaReady((id) => {
    incomingMedia.ready(id);
    favoriteMedia.onMediaReady(id);
  });
  const stopMediaInvalidation = session.onMediaInvalidated((account, messageId) => {
    incomingMedia.invalidateMessage(account, messageId);
    messageReading.invalidateMessage(account, messageId);
    invalidateCardAvatar(client, account, messageId);
  });
  const stopOwnProfileAvatar = session.onEvent((event, account) => {
    if (
      event.kind === "message.committed" &&
      event.data.origin === "live" &&
      event.data.direction === "incoming" &&
      typeof event.data.threadId === "string" &&
      REMINDER_NOTIFICATION_THREADS.has(event.data.threadId)
    ) {
      if (!messageReminders.state(account).routeUnsupported) {
        void messageReminders.refresh(account);
      }
      return;
    }
    if (event.kind !== "contact.updated" || event.data.source !== "remote_sync") return;
    const ownUsername = session.snapshot().accounts.find((a) => a.id === account)?.ownUsername;
    if (ownUsername && event.data.contactId === ownUsername) {
      void avatars.revalidateOwn(account, ownUsername).catch(() => {});
    }
  });
  const stopOwnProfileAvatarGap = session.onEventGap((account) => {
    messageReading.clearAccount(account);
    void messageReminders.refresh(account);
    const ownUsername = session.snapshot().accounts.find((a) => a.id === account)?.ownUsername;
    if (ownUsername) void avatars.revalidateOwn(account, ownUsername).catch(() => {});
  });
  const groups = new Map<string, GroupMutations>();
  const pins = new Map<string, ThreadPinning>();
  const mutes = new Map<string, ThreadMuting>();
  const folds = new Map<string, ThreadFolding>();
  const unreads = new Map<string, ThreadUnread>();
  const callControllers = new Map<string, CallController>();
  const stopSignOut = session.onSignedOut((account) => {
    attachmentDrafts.clear(account);
    incomingMedia.clear(account);
    favoriteMedia.clear(account);
    momentMedia.clear(account);
    ownCover.clear(account);
    messageReading.clearAccount(account);
    messageReminders.clearAccount(account);
    contactRemarkImages.clear(account);
    avatars.clear(account);
    clearCardAvatars(client, account);
    media.get(account)?.close();
    media.delete(account);
    callControllers.get(account)?.close();
    callControllers.delete(account);
    for (const [key, recall] of recalls)
      if ((JSON.parse(key) as string[])[0] === account) {
        recall.close();
        recalls.delete(key);
      }
    for (const [key, pin] of pins)
      if ((JSON.parse(key) as string[])[0] === account) {
        pin.close();
        pins.delete(key);
      }
    for (const [key, mute] of mutes)
      if ((JSON.parse(key) as string[])[0] === account) {
        mute.close();
        mutes.delete(key);
      }
    for (const [key, fold] of folds)
      if ((JSON.parse(key) as string[])[0] === account) {
        fold.close();
        folds.delete(key);
      }
    for (const [key, unread] of unreads)
      if ((JSON.parse(key) as string[])[0] === account) {
        unread.close();
        unreads.delete(key);
      }
    for (const [key, group] of groups)
      if ((JSON.parse(key) as string[])[0] === account) {
        group.close();
        groups.delete(key);
      }
  });
  const logouts = new Map<string, SavedLogin>();
  const logoutKey = (account: string) => `agentwechat-logout:${status.serverId}:${account}`;
  const saveLogout = (account: string, value: SavedLogin | null) => {
    if (value) logouts.set(account, value);
    else logouts.delete(account);
    try {
      if (value) storage(account).setItem(logoutKey(account), JSON.stringify(value));
      else storage(account).removeItem(logoutKey(account));
    } catch {
      /* Memory fallback remains available. */
    }
  };
  function groupCreation(account: string, target = "create"): GroupMutations {
    const context = JSON.stringify([account, target]);
    let creation = groups.get(context);
    if (!creation) {
      const key = `agentwechat-group-v2:${status.serverId}:${context}`;
      creation = new GroupMutations(client, account, {
        read() {
          try {
            const saved: unknown = JSON.parse(storage(account).getItem(key) ?? "null");
            return validGroupReceipt(saved, target) ? saved : null;
          } catch {
            return null;
          }
        },
        write(value) {
          try {
            if (value) storage(account).setItem(key, JSON.stringify(value));
            else storage(account).removeItem(key);
          } catch {
            /* Optional metadata-only recovery. */
          }
        },
      });
      groups.set(context, creation);
    }
    return creation;
  }
  return {
    session,
    cache: persistent,
    attachmentDrafts,
    async clearCache(account) {
      attachmentDrafts.clear(account);
      incomingMedia.clear(account);
      favoriteMedia.clear(account);
      momentMedia.clear(account);
      ownCover.clear(account);
      messageReading.clearAccount(account);
      messageReminders.clearAccount(account);
      contactRemarkImages.clear(account);
      avatars.clear(account);
      clearCardAvatars(client, account);
      await session.clearLocalCache(account);
    },
    simulator,
    endpoint: client.baseUrl.origin,
    mediaStreamUrl:
      options?.mediaStreamUrl ??
      ((relativePath: string) => {
        if (!relativePath.startsWith("/v1/") || relativePath.startsWith("//") || relativePath.includes("://")) {
          throw new Error("Invalid media stream path");
        }
        return new URL(relativePath.slice(1), client.baseUrl).toString();
      }),
    serverId: status.serverId,
    hubVersion: status.version,
    auth: status.auth,
    close() {
      stopSignOut();
      stopCache();
      globalThis.removeEventListener?.("focus", resume);
      globalThis.document?.removeEventListener("visibilitychange", resume);
      session.close();
      attachmentDrafts.clear();
      void persistent.close();
      for (const queue of media.values()) queue.close();
      avatars.close();
      contactRemarkImages.close();
      closeCardAvatars(client);
      stopMedia();
      stopSettings();
      stopMediaInvalidation();
      stopReadingReconcile();
      stopOwnProfileAvatar();
      stopOwnProfileAvatarGap();
      incomingMedia.close();
      favoriteMedia.close();
      momentMedia.close();
      ownCover.close();
      messageReading.close();
      messageReminders.close();
      for (const recall of recalls.values()) recall.close();
      for (const pin of pins.values()) pin.close();
      for (const mute of mutes.values()) mute.close();
      for (const fold of folds.values()) fold.close();
      for (const unread of unreads.values()) unread.close();
      for (const group of groups.values()) group.close();
      for (const call of callControllers.values()) call.close();
      callControllers.clear();
    },
    calls(account) {
      let controller = callControllers.get(account);
      if (!controller) {
        const disabled = options?.callsDisabled === true;
        const callTransport = disabled
          ? null
          : options?.callTransportFactory
            ? options.callTransportFactory(account, client)
            : new BrowserCallTransport(client, account, {
                webSocketFactory: options?.webSocketFactory,
              });
        controller = new CallController({
          transport: callTransport,
          disabled,
          getOwnUsername: () => session.snapshot().accounts.find((item) => item.id === account)?.ownUsername ?? null,
        });
        callControllers.set(account, controller);
      }
      return controller;
    },
    avatars,
    contactRemarkImages,
    incomingMedia,
    favoriteMedia,
    momentMedia,
    ownCover,
    messageReading,
    messageReminders,
    messageRecall(message) {
      const key = JSON.stringify([message.accountId, message.id, message.serverId]);
      let recall = recalls.get(key);
      if (!recall) {
        const storageKey = `agentwechat-recall:${status.serverId}:${key}`;
        recall = new MessageRecall(client, message, {
          read() {
            try {
              return JSON.parse(storage(message.accountId).getItem(storageKey) ?? "null");
            } catch {
              return null;
            }
          },
          write(receipt) {
            try {
              if (receipt) storage(message.accountId).setItem(storageKey, JSON.stringify(receipt));
              else storage(message.accountId).removeItem(storageKey);
            } catch {
              /* Memory keeps the admission key when storage is disabled. */
            }
          },
        });
        recalls.set(key, recall);
      }
      return recall;
    },
    groupCreation,
    threadPinning(account, target) {
      const key = JSON.stringify([account, target]);
      let pin = pins.get(key);
      if (!pin) {
        pin = new ThreadPinning(session, groupCreation(account, target), account, target);
        pins.set(key, pin);
      }
      return pin;
    },
    threadMuting(account, target) {
      const key = JSON.stringify([account, target]);
      let mute = mutes.get(key);
      if (!mute) {
        mute = new ThreadMuting(session, groupCreation(account, target), account, target);
        mutes.set(key, mute);
      }
      return mute;
    },
    threadFolding(account, target) {
      const key = JSON.stringify([account, target]);
      let fold = folds.get(key);
      if (!fold) {
        fold = new ThreadFolding(session, groupCreation(account, target), account, target);
        folds.set(key, fold);
      }
      return fold;
    },
    threadUnread(account, target) {
      const key = JSON.stringify([account, target]);
      let unread = unreads.get(key);
      if (!unread) {
        unread = new ThreadUnread(session, account, target);
        unreads.set(key, unread);
      }
      return unread;
    },
    clearLogout(account) {
      saveLogout(account, null);
    },
    async logout(account) {
      let saved = logouts.get(account);
      try {
        const item = JSON.parse(storage(account).getItem(logoutKey(account)) ?? "null");
        if (
          item &&
          typeof item.key === "string" &&
          item.key.length > 0 &&
          item.key.length <= 200 &&
          (item.operationId === undefined || typeof item.operationId === "string")
        )
          saved = item;
      } catch {
        /* Use memory fallback. */
      }
      if (saved?.operationId) return client.operation(account, saved.operationId);
      const key = saved?.key ?? crypto.randomUUID();
      saveLogout(account, { key });
      const operation = await client.logout(account, key);
      saveLogout(account, { key, operationId: operation.id });
      return operation;
    },
    mediaOutbox(account) {
      let outbox = media.get(account);
      if (!outbox) {
        const key = `agentwechat-media:${status.serverId}:${account}`;
        outbox = new MediaOutbox(
          client,
          account,
          {
            read() {
              try {
                const items = JSON.parse(storage(account).getItem(key) ?? "[]");
                return Array.isArray(items)
                  ? items
                      .filter(
                        (item: PendingMedia) =>
                          typeof item.key === "string" &&
                          typeof item.threadId === "string" &&
                          typeof item.name === "string" &&
                          ["file", "image", "voice", "video"].includes(item.kind) &&
                          (item.batch === undefined || validPendingMediaBatch(item.batch)) &&
                          (item.retrySubmission === undefined || typeof item.retrySubmission === "boolean") &&
                          (item.quote === undefined || validQuoteReference(item.quote)),
                      )
                      .slice(-50)
                  : [];
              } catch {
                return [];
              }
            },
            write(items) {
              try {
                storage(account).setItem(key, JSON.stringify(items));
              } catch {
                /* Optional receipt storage. */
              }
            },
          },
          (messageId) => session.loadSent(account, messageId),
        );
        media.set(account, outbox);
      }
      return outbox;
    },
    loginAttempt(account) {
      const key = `agentwechat-login:${status.serverId}:${account}`;
      return new LoginAttempt(client, account, {
        read() {
          try {
            const saved = JSON.parse(storage(account).getItem(key) ?? "null");
            if (
              saved &&
              typeof saved.key === "string" &&
              saved.key.length > 0 &&
              saved.key.length <= 200 &&
              !/[\r\n]/.test(saved.key) &&
              (saved.operationId === undefined || (typeof saved.operationId === "string" && saved.operationId.length > 0 && saved.operationId.length <= 200)) &&
              (saved.strategy === undefined || saved.strategy === "auto" || saved.strategy === "qr")
            )
              return saved;
          } catch {
            /* Use the in-memory fallback when browser storage is unavailable. */
          }
          return logins.get(account) ?? null;
        },
        write(value) {
          if (value) logins.set(account, value);
          else logins.delete(account);
          try {
            if (value) storage(account).setItem(key, JSON.stringify(value));
            else storage(account).removeItem(key);
          } catch {
            /* The in-memory fallback still supports this page session. */
          }
        },
      });
    },
  };
}
export async function bootstrap(suppliedKey?: string, selectedHub?: string): Promise<Connection | null> {
  const launchKey = new URLSearchParams(location.hash.slice(1)).get("dev");
  const key = suppliedKey ?? launchKey;
  if (launchKey) history.replaceState(null, "", location.pathname + location.search);
  if (!import.meta.env.DEV) return null;
  let hub = selectedHub;
  try {
    hub ??= localStorage.getItem("agentwechat-preview-hub") ?? undefined;
  } catch {}
  const response = await fetch(`/__dev/session${hub ? `?hub=${encodeURIComponent(hub)}` : ""}`, {
    headers: key ? { Authorization: `Bearer ${key}` } : {},
    cache: "no-store",
  });
  if (!response.ok || !response.headers.get("content-type")?.includes("application/json")) return null;
  const data = await response.json();
  let transport: typeof fetch | undefined;
  let webSocketFactory: NativeCallWebSocketFactory | undefined;
  let mediaStreamUrl: ((relativePath: string) => string) | undefined;
  if (data.proxyPath !== undefined) {
    transport = previewFetch(data.endpoint, location.origin, data.proxyPath);
    webSocketFactory = previewWebSocketFactory(data.endpoint, location.origin, data.proxyPath);
    mediaStreamUrl = (relativePath) => previewMediaUrl(relativePath, location.origin, data.proxyPath);
  }
  const connection = await connect(
    data.endpoint,
    data.token,
    data.simulator === true,
    transport,
    undefined,
    webSocketFactory || mediaStreamUrl ? { webSocketFactory, mediaStreamUrl } : undefined,
  );
  if (typeof data.hub === "string")
    try {
      localStorage.setItem("agentwechat-preview-hub", data.hub);
    } catch {}
  return connection;
}
export type PreviewHub = { id: string; name: string; endpoint: string };
export async function previewHubs(): Promise<PreviewHub[]> {
  if (!import.meta.env.DEV) return [];
  const response = await fetch("/__dev/connections", { cache: "no-store" });
  if (!response.ok || !response.headers.get("content-type")?.includes("application/json")) return [];
  const value = await response.json();
  return Array.isArray(value)
    ? value.filter(
        (item) =>
          item && typeof item.id === "string" && /^[a-z0-9-]{1,48}$/.test(item.id) && typeof item.name === "string" && typeof item.endpoint === "string",
      )
    : [];
}
export async function control(body: Record<string, unknown>): Promise<void> {
  const response = await fetch("/__dev/control", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error("Simulator control failed");
}

export async function simulatorClock(): Promise<number> {
  const response = await fetch("/__dev/state", { cache: "no-store" });
  if (!response.ok) throw new Error("Simulator clock unavailable");
  const value = await response.json();
  if (typeof value.clock !== "number") throw new Error("Invalid simulator clock");
  return value.clock;
}
