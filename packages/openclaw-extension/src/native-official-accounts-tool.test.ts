import test from "node:test";
import assert from "node:assert/strict";
import type { OpenClawPluginApi, OpenClawPluginToolContext } from "openclaw/plugin-sdk/core";
import {
  NativeApiError,
  type ArticleMedia,
  type FollowOfficialAccountRequest,
  type MessageArticle,
  type NativeOperation,
  type NativeWeChatClient,
  type OfficialAccount,
  type OfficialAccountFeed,
  type OfficialAccountFeedQuery,
  type OfficialAccountList,
  type OfficialAccountMenu,
  type OfficialAccountMenuClickRequest,
  type OfficialAccountSearchResult,
  type OfficialAccountsQuery,
} from "@agent-wechat/shared";
import type { ensureNativeHost } from "./native-host.ts";
import type { OwnerRouteResolver, OwnerSessionReader, StoredSession } from "./owner-session-guard.ts";
import { createNativeOfficialAccountsTools, registerNativeOfficialAccountsTools } from "./native-official-accounts-tool.ts";

interface MutableFixtureConfig {
  channels: {
    "agent-wechat": {
      native: {
        mode: "external";
        endpoint: string;
        accountId: string;
        token: string;
        consumerStateDir: string;
      };
    };
  };
}

interface ToolDetailsShape {
  accountId: string;
  action: string;
  untrustedExternalData?: true;
  untrustedDataNotice?: string;
  result: Record<string, unknown>;
}

function detailsOf(output: { details?: unknown }): ToolDetailsShape {
  return output.details as ToolDetailsShape;
}

function fixture(
  extra: Record<string, unknown> = {},
  deps: { sessions?: OwnerSessionReader; routing?: OwnerRouteResolver; operationWaitMs?: number; operationPollMs?: number } = {},
) {
  const cfg: MutableFixtureConfig = {
    channels: {
      "agent-wechat": {
        native: {
          mode: "external",
          endpoint: "http://127.0.0.1:6174",
          accountId: "a",
          token: "fixture-secret",
          consumerStateDir: "/private/fixture",
        },
      },
    },
  };
  const calls: unknown[] = [];
  const context = {
    senderIsOwner: true,
    memoryAudience: { kind: "owner-private", agentId: "owner" },
    getRuntimeConfig: () => cfg,
    assertInvocationCurrent() {},
    assertMemoryAudienceCurrent() {},
    ...extra,
  } as unknown as OpenClawPluginToolContext;
  let after = () => {};
  let onMenu: (() => void) | null = null;
  let menuError: Error | null = null;
  let articleMarkdown = "# Article\n\nBody text.";
  let articleMedia: ArticleMedia[] | undefined;
  let pollReplies: Array<Partial<NativeOperation>> = [];
  const hostStarts = { count: 0 };

  const client: Pick<
    NativeWeChatClient,
    | "officialAccounts"
    | "officialAccount"
    | "officialAccountMenu"
    | "officialAccountsFeed"
    | "messageArticle"
    | "searchOfficialAccounts"
    | "followOfficialAccount"
    | "unfollowOfficialAccount"
    | "clickOfficialAccountMenu"
    | "operation"
  > = {
    officialAccounts: async (accountId: string, query?: OfficialAccountsQuery, signal?: AbortSignal): Promise<OfficialAccountList> => {
      calls.push(["list", accountId, query, signal]);
      after();
      return {
        items: [
          {
            id: "gh_demo",
            displayName: "Demo",
            kind: "subscription",
            followed: true,
            verified: true,
            starred: false,
            muted: false,
            pinned: false,
            hasMenu: false,
            menuItemCount: 0,
            avatarAvailable: false,
          },
        ],
        total: 1,
      };
    },
    officialAccount: async (accountId: string, id: string, signal?: AbortSignal): Promise<OfficialAccount> => {
      calls.push(["get", accountId, id, signal]);
      after();
      return {
        id,
        displayName: "Demo",
        kind: "subscription",
        followed: true,
        verified: true,
        starred: false,
        muted: false,
        pinned: false,
        hasMenu: id === "gh_with_menu",
        menuItemCount: id === "gh_with_menu" ? 1 : 0,
        avatarAvailable: false,
      };
    },
    officialAccountMenu: async (accountId: string, id: string, signal?: AbortSignal): Promise<OfficialAccountMenu> => {
      calls.push(["menu", accountId, id, signal]);
      onMenu?.();
      if (menuError) throw menuError;
      return {
        accountId: id,
        displayName: "Demo",
        hasMenu: true,
        buttons: [{ id: "101", name: "Help", kind: "click", key: "k_help" }],
      };
    },
    officialAccountsFeed: async (accountId: string, query?: OfficialAccountFeedQuery, signal?: AbortSignal): Promise<OfficialAccountFeed> => {
      calls.push(["feed", accountId, query, signal]);
      after();
      return {
        items: [
          {
            messageId: "m_1",
            accountId: "gh_demo",
            accountName: "Demo",
            accountKind: "subscription",
            articles: [{ index: 0, title: "Lead", articleReadable: true }],
          },
        ],
      };
    },
    messageArticle: async (accountId: string, messageId: string, options?: AbortSignal | { item?: number; signal?: AbortSignal }): Promise<MessageArticle> => {
      calls.push(["read", accountId, messageId, options]);
      after();
      return {
        url: "https://mp.weixin.qq.com/s/demo",
        title: "Lead",
        markdown: articleMarkdown,
        ...(articleMedia ? { media: articleMedia } : {}),
      };
    },
    searchOfficialAccounts: async (accountId: string, query: string, signal?: AbortSignal): Promise<OfficialAccountSearchResult> => {
      calls.push(["search", accountId, query, signal]);
      after();
      return {
        query,
        displayName: "Demo",
        kind: "subscription",
        verified: true,
        followed: false,
        hasMenu: true,
        menuItemCount: 1,
        targetRef: "sealed-ref-1",
        expiresAt: 1_800_000_000,
      };
    },
    followOfficialAccount: async (
      accountId: string,
      input: FollowOfficialAccountRequest,
      idempotencyKey: string,
      signal?: AbortSignal,
    ): Promise<NativeOperation> => {
      calls.push(["follow", accountId, input, idempotencyKey, signal]);
      after();
      return {
        id: "op_follow",
        accountId: "a",
        kind: "contact_mutation",
        state: "queued",
        createdAt: "2026-12-25T00:00:00Z",
        updatedAt: "2026-12-25T00:00:00Z",
        result: {},
      };
    },
    unfollowOfficialAccount: async (accountId: string, id: string, signal?: AbortSignal): Promise<NativeOperation> => {
      calls.push(["unfollow", accountId, id, signal]);
      after();
      return {
        id: "op_unfollow",
        accountId: "a",
        kind: "contact_mutation",
        state: "queued",
        createdAt: "2026-12-25T00:00:00Z",
        updatedAt: "2026-12-25T00:00:00Z",
        result: {},
      };
    },
    clickOfficialAccountMenu: async (
      accountId: string,
      id: string,
      input: OfficialAccountMenuClickRequest,
      idempotencyKey: string,
      signal?: AbortSignal,
    ): Promise<NativeOperation> => {
      calls.push(["menu_click", accountId, id, input, idempotencyKey, signal]);
      after();
      return {
        id: "op_click",
        accountId: "a",
        kind: "contact_mutation",
        state: "queued",
        createdAt: "2026-12-25T00:00:00Z",
        updatedAt: "2026-12-25T00:00:00Z",
        result: {},
      };
    },
    operation: async (accountId: string, operationId: string, signal?: AbortSignal): Promise<NativeOperation> => {
      calls.push(["operation", accountId, operationId, signal]);
      const next = pollReplies.shift() ?? { state: "queued", result: {} };
      return {
        id: operationId,
        accountId,
        kind: "contact_mutation",
        state: "queued",
        createdAt: "2026-12-25T00:00:00Z",
        updatedAt: "2026-12-25T00:00:00Z",
        result: {},
        ...next,
      };
    },
  };

  const host: typeof ensureNativeHost = async () => {
    hostStarts.count += 1;
    return { client: client as NativeWeChatClient } as Awaited<ReturnType<typeof ensureNativeHost>>;
  };

  const tools = createNativeOfficialAccountsTools(context, {
    operationWaitMs: 0,
    operationPollMs: 1,
    ...deps,
    host,
  });
  return {
    tools,
    context,
    cfg,
    calls,
    hostStarts,
    setMenuError: (error: Error | null) => {
      menuError = error;
    },
    setOnMenu: (fn: (() => void) | null) => {
      onMenu = fn;
    },
    setArticleMarkdown: (value: string) => {
      articleMarkdown = value;
    },
    setArticleMedia: (value: ArticleMedia[] | undefined) => {
      articleMedia = value;
    },
    setPollReplies: (replies: Array<Partial<NativeOperation>>) => {
      pollReplies = [...replies];
    },
    after: (fn: () => void) => {
      after = fn;
    },
    run: (input: unknown, signal?: AbortSignal) => tools[0].execute("test", input, signal),
  };
}

const ownerDelivery = { channel: "agent-wechat", to: "wechat:wxid_owner", accountId: "default" };
const ownerChat = {
  sessionId: "s1",
  chatType: "direct",
  delivery: {
    kind: "external",
    context: ownerDelivery,
  },
} as unknown as StoredSession;

function cliBridge(
  extra: Record<string, unknown> = {},
  stored: StoredSession = ownerChat,
  resolve: OwnerRouteResolver["resolveAgentRoute"] = ((input: { channel: string; peer?: { id: string } }) => ({
    agentId: "main",
    sessionKey: `agent:main:${input.channel}:direct:${String(input.peer?.id ?? "").toLowerCase()}`,
    dmScope: "per-channel-peer",
  })) as unknown as OwnerRouteResolver["resolveAgentRoute"],
  mode: "async-only" | "both" | "sync-only" = "async-only",
) {
  const store: {
    entry: StoredSession;
    reads: number;
    syncReads: number;
    failReads: boolean;
    changeAtRead: number;
    laterEntry: StoredSession;
  } = {
    entry: stored,
    reads: 0,
    syncReads: 0,
    failReads: false,
    changeAtRead: Number.POSITIVE_INFINITY,
    laterEntry: undefined,
  };
  const sessions: OwnerSessionReader = {
    resolveStorePath: () => "/private/store",
    ...(mode !== "async-only"
      ? {
          getSessionEntry: () => {
            store.syncReads += 1;
            if (mode === "both") {
              throw Error("deprecated sync getSessionEntry must not be called when getSessionEntryAsync exists");
            }
            return store.entry;
          },
        }
      : {}),
    ...(mode !== "sync-only"
      ? {
          getSessionEntryAsync: async () => {
            store.reads += 1;
            if (store.failReads) throw Error("store busy");
            return store.reads >= store.changeAtRead ? store.laterEntry : store.entry;
          },
        }
      : {}),
  };
  const routing: OwnerRouteResolver = { resolveAgentRoute: resolve };
  const f = fixture(
    {
      memoryAudience: undefined,
      assertMemoryAudienceCurrent: undefined,
      agentId: "main",
      sessionKey: "agent:main:agent-wechat:direct:wxid_owner",
      sessionId: "s1",
      requesterSenderId: "wxid_owner",
      messageChannel: "agent-wechat",
      agentAccountId: "default",
      deliveryContext: ownerDelivery,
      ...extra,
    },
    { sessions, routing },
  );
  return Object.assign(f, { store });
}

test("wechat_official_accounts is optional and hidden outside a live private owner session", () => {
  for (const senderIsOwner of [undefined, false, 1, "true"]) assert.equal(fixture({ senderIsOwner }).tools.length, 0);
  for (const memoryAudience of [undefined, { kind: "conversation" }]) assert.equal(fixture({ memoryAudience }).tools.length, 0);
  assert.equal(fixture({ assertMemoryAudienceCurrent: undefined }).tools.length, 0);
  assert.equal(fixture({ assertInvocationCurrent: undefined }).tools.length, 0);
  assert.equal(fixture({ agentAccountId: "other" }).tools.length, 0);
  assert.equal(fixture().tools.length, 1);
  assert.equal(fixture().tools[0].name, "wechat_official_accounts");

  const registered: unknown[][] = [];
  registerNativeOfficialAccountsTools({
    registerTool: (...args: unknown[]) => registered.push(args),
  } as unknown as OpenClawPluginApi);
  assert.equal((registered[0][0] as { contextVersion: number }).contextVersion, 2);
  assert.deepEqual(registered[0][1], { names: ["wechat_official_accounts"], optional: true });
});

test("all eight approved actions forward clean arguments and mark third-party data as untrusted", async () => {
  const f = fixture();

  const listed = detailsOf(await f.run({ action: "list", query: "demo", kind: "subscription", starred: true, limit: 25, cursor: "c1" }));
  assert.equal(listed.untrustedExternalData, true);
  assert.match(listed.untrustedDataNotice ?? "", /untrusted data/i);
  assert.deepEqual(f.calls[0], ["list", "a", { q: "demo", kind: "subscription", starred: true, limit: 25, cursor: "c1" }, undefined]);

  const got = detailsOf(await f.run({ action: "get", id: "gh_with_menu" }));
  assert.equal(got.untrustedExternalData, true);
  const menu = got.result.menu as Array<{ key?: string }>;
  assert.equal(menu.length, 1);
  assert.equal(menu[0].key, "k_help");

  // Account without menu skips officialAccountMenu completely.
  const callsBeforeNoMenu = f.calls.length;
  const gotNoMenu = detailsOf(await f.run({ action: "get", id: "gh_no_menu" }));
  assert.equal(gotNoMenu.result.menu, undefined);
  assert.equal(f.calls.length, callsBeforeNoMenu + 1);

  // Older hub returning 404/405 for menu route still returns profile details cleanly.
  f.setMenuError(new NativeApiError(404, "not_found"));
  const gotFallback = detailsOf(await f.run({ action: "get", id: "gh_with_menu" }));
  assert.equal(gotFallback.result.menu, undefined);
  assert.equal(gotFallback.result.id, "gh_with_menu");

  // Non-404/405 menu errors propagate instead of being silently swallowed.
  f.setMenuError(new NativeApiError(500, "internal_error"));
  await assert.rejects(f.run({ action: "get", id: "gh_with_menu" }), /internal_error/);

  // Abort during menu fetch rethrows even on 404.
  const abortController = new AbortController();
  f.setOnMenu(() => abortController.abort(new Error("cancelled")));
  f.setMenuError(new NativeApiError(404, "not_found"));
  await assert.rejects(f.run({ action: "get", id: "gh_with_menu" }, abortController.signal), /not_found/);
  f.setOnMenu(null);
  f.setMenuError(null);

  const feed = detailsOf(await f.run({ action: "feed", id: "gh_demo", limit: 10, cursor: "fc1" }));
  assert.equal(feed.untrustedExternalData, true);
  assert.deepEqual(f.calls.at(-1), ["feed", "a", { accountId: "gh_demo", limit: 10, cursor: "fc1" }, undefined]);

  const article = detailsOf(await f.run({ action: "read", messageId: "m_1", item: 2 }));
  assert.equal(article.untrustedExternalData, true);
  assert.equal(article.result.markdownTruncated, false);
  assert.deepEqual(f.calls.at(-1), ["read", "a", "m_1", { item: 2, signal: undefined }]);

  const search = detailsOf(await f.run({ action: "search", query: "exact_id" }));
  assert.equal(search.untrustedExternalData, true);
  assert.deepEqual(f.calls.at(-1), ["search", "a", "exact_id", undefined]);

  const followByRef = detailsOf(await f.run({ action: "follow", targetRef: "sealed-ref-1", idempotencyKey: "k-follow-1" }));
  assert.equal(followByRef.untrustedExternalData, undefined);
  assert.deepEqual(f.calls.at(-1), ["follow", "a", { targetRef: "sealed-ref-1" }, "k-follow-1", undefined]);

  await f.run({ action: "follow", id: "gh_demo", idempotencyKey: "k-follow-2" });
  assert.deepEqual(f.calls.at(-1), ["follow", "a", { id: "gh_demo" }, "k-follow-2", undefined]);

  await f.run({ action: "unfollow", id: "gh_demo" });
  assert.deepEqual(f.calls.at(-1), ["unfollow", "a", "gh_demo", undefined]);

  await f.run({ action: "menu_click", id: "gh_with_menu", buttonId: 101, key: "k_help", idempotencyKey: "k-click-1" });
  assert.deepEqual(f.calls.at(-1), ["menu_click", "a", "gh_with_menu", { buttonId: 101, key: "k_help" }, "k-click-1", undefined]);
});

test("read truncates oversized article Markdown cleanly and deduplicates/caps article media", async () => {
  const f = fixture();
  f.setArticleMarkdown(`${"a".repeat(39_999)}😀tail`);
  const res = detailsOf(await f.run({ action: "read", messageId: "m_long" }));
  assert.equal(res.result.markdownTruncated, true);
  assert.equal(res.result.mediaTruncated, false);
  const markdown = res.result.markdown as string;
  assert.equal(markdown.length, 39_999);
  assert.equal(markdown.endsWith("a"), true);

  // Direct image already present in Markdown is omitted; remaining media is capped at 30 items.
  f.setArticleMarkdown("Intro\n\n![](https://img.example/inline.png)");
  const manyMedia: ArticleMedia[] = [
    { kind: "image", sourceKind: "direct", url: "https://img.example/inline.png" },
    ...Array.from({ length: 35 }, (_, idx) => ({
      kind: "video" as const,
      sourceKind: "direct" as const,
      url: `https://video.example/clip-${idx}.mp4`,
    })),
  ];
  f.setArticleMedia(manyMedia);
  const capped = detailsOf(await f.run({ action: "read", messageId: "m_media" }));
  assert.equal(capped.result.mediaTruncated, true);
  const returnedMedia = capped.result.media as ArticleMedia[];
  assert.equal(returnedMedia.length, 30);
  assert.equal(
    returnedMedia.some((m) => m.url === "https://img.example/inline.png"),
    false,
  );
  f.setArticleMedia(undefined);
});

test("changing actions poll briefly to surface terminal success or WeChat rejection", async () => {
  const f = fixture({}, { operationWaitMs: 500, operationPollMs: 1 });

  f.setPollReplies([
    { state: "running" },
    { state: "succeeded", result: { accountId: "gh_demo", relationship: "awaiting_contact_sync", profileProjection: "awaiting_contact_sync" } },
    { state: "succeeded", result: { accountId: "gh_demo", relationship: "followed", profileProjection: "complete" } },
  ]);
  const ok = detailsOf(await f.run({ action: "follow", id: "gh_demo", idempotencyKey: "k-poll-ok" }));
  assert.equal(ok.result.state, "succeeded");
  assert.equal((ok.result.result as Record<string, unknown>).relationship, "followed");
  assert.equal((ok.result.result as Record<string, unknown>).profileProjection, "complete");

  f.setPollReplies([{ state: "failed", result: { remoteOutcome: "rejected", serviceCode: -44 } }]);
  const rejected = detailsOf(await f.run({ action: "menu_click", id: "gh_demo", buttonId: 101, key: "k_help", idempotencyKey: "k-poll-rej" }));
  assert.equal(rejected.result.state, "failed");
  assert.equal((rejected.result.result as Record<string, unknown>).serviceCode, -44);

  // If still queued after waitMs, returns queued cleanly so the caller knows not to claim success.
  const slow = fixture({}, { operationWaitMs: 5, operationPollMs: 10 });
  slow.setPollReplies([{ state: "queued" }]);
  const stillQueued = detailsOf(await slow.run({ action: "unfollow", id: "gh_demo" }));
  assert.equal(stillQueued.result.state, "queued");
});

test("rejects unknown actions, commenting, account spoofing, bad ids, and missing or disallowed idempotency keys", async () => {
  const f = fixture();
  for (const input of [
    null,
    [],
    { action: "comment", messageId: "m_1", text: "nope" },
    { action: "notices", id: "gh_demo" },
    { action: "toString" },
    { action: "constructor", id: "gh_demo" },
    { action: "list", accountId: "other" },
    { action: "list", limit: 201 },
    { action: "list", kind: "unknown" },
    { action: "get", id: "room@chatroom" },
    { action: "get", id: "gh_demo bad" },
    { action: "read", messageId: "m_1", item: -1 },
    { action: "read", messageId: "m_1", item: 1.5 },
    { action: "follow", idempotencyKey: "k1" },
    { action: "follow", id: "gh_demo", targetRef: "ref", idempotencyKey: "k1" },
    { action: "follow", id: "gh_demo" },
    { action: "follow", id: "gh_demo", idempotencyKey: "   " },
    { action: "follow", id: "gh_demo", idempotencyKey: " padded " },
    { action: "follow", id: "gh_demo", idempotencyKey: "bad\nkey" },
    { action: "unfollow", id: "gh_demo", idempotencyKey: "k1" },
    { action: "menu_click", id: "gh_demo", buttonId: -1, key: "k", idempotencyKey: "k1" },
    { action: "menu_click", id: "gh_demo", buttonId: 1, key: "k" },
    { action: "menu_click", id: "gh_demo", buttonId: 1, key: "k", idempotencyKey: "   " },
    { action: "menu_click", id: "gh_demo", buttonId: 1, key: "k\n", idempotencyKey: "k1" },
  ]) {
    await assert.rejects(f.run(input), Error, JSON.stringify(input));
  }
  assert.equal(f.calls.length, 0);
  assert.equal(f.hostStarts.count, 0);
});

test("CLI bridge enforces context visibility without sync reads on async hosts and refuses every action on invalid stored sessions", async () => {
  // Async-only host (no sync getSessionEntry) and 2026.12.20 host with both methods:
  // visibility uses context only and never calls deprecated sync getSessionEntry.
  for (const mode of ["async-only", "both"] as const) {
    const f = cliBridge({}, ownerChat, undefined, mode);
    assert.equal(f.tools.length, 1, mode);
    await f.run({ action: "list" });
    assert.equal(f.calls.length, 1, mode);
    assert.equal(f.store.syncReads, 0, mode);
    assert.equal(f.store.reads, 3, mode);
  }

  // Context without deliveryContext.to still lists the tool for the owner's direct chat.
  const noTo = cliBridge({ deliveryContext: { channel: "agent-wechat", accountId: "default" } }, ownerChat, undefined, "both");
  assert.equal(noTo.tools.length, 1);
  await noTo.run({ action: "list" });
  assert.equal(noTo.store.syncReads, 0);
  assert.equal(noTo.store.reads, 3);

  // Hidden on async hosts from group chats, non-owners, disagreeing deliveryContext,
  // internal channels, background runs, and non-external input provenance.
  for (const extra of [
    { senderIsOwner: false },
    {
      sessionKey: "agent:main:agent-wechat:group:12345@chatroom",
      deliveryContext: { channel: "agent-wechat", to: "wechat:12345@chatroom", accountId: "default" },
    },
    {
      sessionKey: "agent:main:agent-wechat:group:12345@chatroom",
      deliveryContext: { channel: "agent-wechat", accountId: "default" },
    },
    { deliveryContext: { channel: "agent-wechat", to: "wechat:wxid_alice", accountId: "default" } },
    { messageChannel: "webchat", deliveryContext: { channel: "webchat", to: "wxid_owner" } },
    { backgroundRun: { sourceSessionKey: "agent:main:main" } },
    { inputProvenance: { kind: "internal_system" } },
    { inputProvenance: { kind: "inter_session" } },
  ]) {
    const hidden = cliBridge(extra, ownerChat, undefined, "both");
    assert.equal(hidden.tools.length, 0, JSON.stringify(extra));
    assert.equal(hidden.store.syncReads, 0, JSON.stringify(extra));
  }

  // Older hosts without getSessionEntryAsync keep synchronous stored-session visibility.
  const legacy = cliBridge({ deliveryContext: undefined }, ownerChat, undefined, "sync-only");
  assert.equal(legacy.tools.length, 1);
  assert.equal(legacy.store.syncReads, 1);
  assert.equal(
    cliBridge({ deliveryContext: undefined }, { ...ownerChat, chatType: "group" } as unknown as StoredSession, undefined, "sync-only").tools.length,
    0,
  );
  assert.equal(cliBridge({ deliveryContext: undefined }, null as unknown as StoredSession, undefined, "sync-only").tools.length, 0);

  // On async hosts, if the stored session is invalid (group, reset/stale, missing,
  // spawned, internal, or cron/none), the tool may be listed from context but every
  // action — reads and writes alike — must be refused before host start or daemon call.
  const invalidStoredSessions = [
    ["reset or stale session", { ...ownerChat, sessionId: "s0" }],
    ["missing session", null],
    ["spawned sub-agent", { ...ownerChat, spawnedBy: "agent:main:main" }],
    ["non-direct (group)", { ...ownerChat, chatType: "group" }],
    ["internal delivery", { ...ownerChat, delivery: { kind: "internal" } }],
    ["no external delivery (cron)", { ...ownerChat, delivery: { kind: "none" } }],
  ] as const;
  const allActions: Array<Record<string, unknown>> = [
    { action: "list" },
    { action: "get", id: "gh_demo" },
    { action: "feed" },
    { action: "read", messageId: "m_1" },
    { action: "search", query: "exact_id" },
    { action: "follow", id: "gh_demo", idempotencyKey: "k-refuse-follow" },
    { action: "unfollow", id: "gh_demo" },
    { action: "menu_click", id: "gh_with_menu", buttonId: 101, key: "k_help", idempotencyKey: "k-refuse-click" },
  ];
  for (const [label, stored] of invalidStoredSessions) {
    const denied = cliBridge({}, stored as unknown as StoredSession, undefined, "both");
    assert.equal(denied.tools.length, 1, `${label}: visible from context on async host`);
    for (const input of allActions) {
      await assert.rejects(denied.run(input), /private OpenClaw owner session is required/, `${label} ${String(input.action)}`);
    }
    assert.equal(denied.calls.length, 0, `${label}: no daemon calls`);
    assert.equal(denied.hostStarts.count, 0, `${label}: refused before host start`);
    assert.equal(denied.store.syncReads, 0, `${label}: never called sync getSessionEntry`);
  }
});

test("CLI bridge rechecks stored owner session before host, before call, and before release with after-change guidance", async () => {
  const followChanged = cliBridge();
  followChanged.store.changeAtRead = 3;
  followChanged.store.laterEntry = { ...ownerChat, sessionId: "other" } as unknown as StoredSession;
  await assert.rejects(followChanged.run({ action: "follow", id: "gh_demo", idempotencyKey: "k1" }), /may already have been made.*same idempotency key/);

  const unfollowChanged = cliBridge();
  unfollowChanged.store.changeAtRead = 3;
  unfollowChanged.store.laterEntry = { ...ownerChat, sessionId: "other" } as unknown as StoredSession;
  await assert.rejects(unfollowChanged.run({ action: "unfollow", id: "gh_demo" }), /may already have been made.*Inspect the Official Account/);

  // resolveStorePath throwing on post-mutation recheck (call 3: after pre-host and pre-effect reads)
  // must still emit the after-change warning without touching deprecated sync getSessionEntry.
  let resolveCalls = 0;
  const resolveThrows = fixture(
    {
      memoryAudience: undefined,
      assertMemoryAudienceCurrent: undefined,
      agentId: "main",
      sessionKey: "agent:main:agent-wechat:direct:wxid_owner",
      sessionId: "s1",
      requesterSenderId: "wxid_owner",
      messageChannel: "agent-wechat",
      agentAccountId: "default",
      deliveryContext: ownerDelivery,
    },
    {
      sessions: {
        resolveStorePath: () => {
          resolveCalls += 1;
          if (resolveCalls >= 3) throw Error("store path failed");
          return "/private/store";
        },
        getSessionEntry: () => {
          throw Error("deprecated sync getSessionEntry must not be called when getSessionEntryAsync exists");
        },
        getSessionEntryAsync: async () => ownerChat,
      },
      routing: {
        resolveAgentRoute: ((input: { channel: string; peer?: { id: string } }) => ({
          agentId: "main",
          sessionKey: `agent:main:${input.channel}:direct:${String(input.peer?.id ?? "").toLowerCase()}`,
          dmScope: "per-channel-peer",
        })) as unknown as OwnerRouteResolver["resolveAgentRoute"],
      },
    },
  );
  await assert.rejects(
    resolveThrows.run({ action: "follow", id: "gh_demo", idempotencyKey: "k-throw" }),
    /Could not reread the OpenClaw session before returning; a change may already have been made.*same idempotency key/,
  );
  assert.equal(resolveThrows.calls.length, 1);
  assert.equal(resolveCalls, 3);

  const configChanged = fixture();
  configChanged.after(() => {
    configChanged.cfg.channels["agent-wechat"].native.accountId = "other";
  });
  await assert.rejects(configChanged.run({ action: "list" }), (error: unknown) => {
    assert.ok(error instanceof Error);
    assert.match(error.message, /configuration changed/i);
    assert.doesNotMatch(error.message, /a change may already have been made/i);
    return true;
  });

  // With host memoryAudience "owner-private", a post-mutation guard failure still
  // warns that the change may already have been made with the action's hint.
  const followConfigChanged = fixture();
  followConfigChanged.after(() => {
    followConfigChanged.cfg.channels["agent-wechat"].native.accountId = "other";
  });
  await assert.rejects(
    followConfigChanged.run({ action: "follow", id: "gh_demo", idempotencyKey: "k-cfg" }),
    /configuration changed.*a change may already have been made.*same idempotency key/,
  );

  const unfollowAudienceRevoked = fixture();
  unfollowAudienceRevoked.after(() => {
    unfollowAudienceRevoked.context.assertMemoryAudienceCurrent = () => {
      throw Error("audience expired");
    };
  });
  await assert.rejects(
    unfollowAudienceRevoked.run({ action: "unfollow", id: "gh_demo" }),
    /audience expired.*a change may already have been made.*Inspect the Official Account/,
  );

  // AbortSignal aborts rethrow unwrapped even after a changing action.
  const abortController = new AbortController();
  const followAborted = fixture();
  followAborted.after(() => {
    abortController.abort(new Error("turn cancelled"));
  });
  await assert.rejects(
    followAborted.tools[0].execute("test", { action: "follow", id: "gh_demo", idempotencyKey: "k-abort" }, abortController.signal),
    (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.match(error.message, /turn cancelled/);
      assert.doesNotMatch(error.message, /a change may already have been made/i);
      return true;
    },
  );
});
