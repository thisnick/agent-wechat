import assert from "node:assert/strict";
import test from "node:test";
import { NATIVE_MAX_SOURCE_BYTES, NativeApiError } from "@agent-wechat/shared";
import { desktopMediaStreamUrl } from "../src/desktop.ts";
import {
  downloadAllMomentMedia,
  extensionForContentType,
  momentMediaDownloadVariant,
  momentPostDownloadAction,
  momentPostHasOverflowMenu,
  sanitizeFilename,
  saveMediaToDisk,
  suggestMediaFilename,
} from "../src/media-download.ts";
import { previewMediaUrl } from "../src/preview-transport.ts";
import {
  appendQueryParam,
  computeTicketRenewalDelayMs,
  isTicketEndpointUnsupported,
  mediaContentPath,
  resolveBrowserMediaUrl,
  resolveMediaStreamUrl,
  useMediaStreamUrl,
} from "../src/use-media-stream.ts";
import { mountHook } from "./fixtures/react-dom-harness.mjs";

const TEST_PROXY_BASE = "http://127.0.0.1:49152/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

test("desktopMediaStreamUrl builds authenticated loopback HTTP URLs and rejects invalid bases or paths", () => {
  const assetPath = mediaContentPath("acc1", { kind: "asset", assetId: "a/1", representation: "original" });
  assert.equal(assetPath, "/v1/accounts/acc1/media/a%2F1/content?representation=original");
  assert.equal(
    desktopMediaStreamUrl("conn-1", assetPath, TEST_PROXY_BASE),
    `${TEST_PROXY_BASE}/v1/accounts/acc1/media/a%2F1/content?representation=original&connectionId=conn-1`,
  );

  const momentPath = mediaContentPath("acc1", { kind: "moment", postId: "post_9", index: 0, variant: "full" });
  assert.equal(momentPath, "/v1/accounts/acc1/moments/post_9/media/0/content?variant=full");
  assert.equal(
    desktopMediaStreamUrl("local", momentPath, TEST_PROXY_BASE),
    `${TEST_PROXY_BASE}/v1/accounts/acc1/moments/post_9/media/0/content?variant=full&connectionId=local`,
  );

  const favChannelsPath = mediaContentPath("acc1", { kind: "favorite_channels", favoriteId: 16, variant: "full" });
  assert.equal(favChannelsPath, "/v1/accounts/acc1/favorites/16/channels/content?variant=full");
  assert.equal(
    desktopMediaStreamUrl("local", favChannelsPath, TEST_PROXY_BASE),
    `${TEST_PROXY_BASE}/v1/accounts/acc1/favorites/16/channels/content?variant=full&connectionId=local`,
  );
  assert.equal(
    mediaContentPath("acc1", { kind: "favorite_channels", favoriteId: 16, variant: "thumb" }),
    "/v1/accounts/acc1/favorites/16/channels/content?variant=thumb",
  );
  assert.throws(() => mediaContentPath("acc1", { kind: "favorite_channels", favoriteId: 0 }), /Invalid Favorites Channels ID/);

  assert.throws(
    () => desktopMediaStreamUrl("local", "https://evil.example/v1/accounts/a/media/1/content", TEST_PROXY_BASE),
    /Invalid desktop media content path/,
  );
  assert.throws(() => desktopMediaStreamUrl("local", "/other/path", TEST_PROXY_BASE), /Invalid desktop media content path/);
  assert.throws(
    () => desktopMediaStreamUrl("local", assetPath, "https://evil.example:49152/0123456789abcdef0123456789abcdef"),
    /Invalid desktop media stream base URL/,
  );
  assert.throws(() => desktopMediaStreamUrl("local", assetPath, "http://127.0.0.1:49152/short"), /Invalid desktop media stream base URL/);
});

test("previewMediaUrl and resolveBrowserMediaUrl preserve multi-hub proxy prefixes and reject invalid paths", () => {
  const proxied = previewMediaUrl("/v1/accounts/a/media/m1/content?ticket=tok123", "http://127.0.0.1:5173", "/__hubs/work");
  assert.equal(proxied, "http://127.0.0.1:5173/__hubs/work/v1/accounts/a/media/m1/content?ticket=tok123");
  assert.equal(appendQueryParam(proxied, "download", "1"), "http://127.0.0.1:5173/__hubs/work/v1/accounts/a/media/m1/content?ticket=tok123&download=1");

  assert.throws(() => previewMediaUrl("https://evil.invalid/v1/x", "http://127.0.0.1:5173", "/__hubs/work"), /Unexpected preview hub media path/);
  assert.throws(() => previewMediaUrl("/v1/accounts/a/media/m1/content", "http://127.0.0.1:5173", "/__hubs/../evil"), /Invalid preview proxy/);

  const proxyConn = {
    endpoint: "https://hub.example:6174",
    mediaStreamUrl: (path) => previewMediaUrl(path, "https://ui.example:8444", "/__hubs/team"),
    session: { client: { baseUrl: new URL("https://hub.example:6174/") } },
  };
  assert.equal(
    resolveBrowserMediaUrl(proxyConn, "/v1/accounts/a/moments/p1/media/0/content?ticket=abc"),
    "https://ui.example:8444/__hubs/team/v1/accounts/a/moments/p1/media/0/content?ticket=abc",
  );

  const directConn = {
    endpoint: "https://hub.example:6174",
    session: { client: { baseUrl: new URL("https://hub.example:6174/") } },
  };
  assert.equal(
    resolveBrowserMediaUrl(directConn, "/v1/accounts/a/media/m1/content?ticket=xyz"),
    "https://hub.example:6174/v1/accounts/a/media/m1/content?ticket=xyz",
  );
});

test("suggestMediaFilename formats Chat, Favorites, and Moments filenames cleanly with sanitization and extensions", () => {
  assert.equal(extensionForContentType("image/jpeg; charset=utf-8"), ".jpg");
  assert.equal(extensionForContentType("image/webp"), ".webp");
  assert.equal(extensionForContentType("video/quicktime"), ".mov");
  assert.equal(extensionForContentType("application/octet-stream"), "");

  assert.equal(sanitizeFilename("../../bad:file*name?.png"), "bad_file_name_.png");
  assert.equal(sanitizeFilename("..."), "");

  // Chat / Favorites verified filenames
  assert.equal(suggestMediaFilename({ kind: "asset", assetId: "a1", mediaKind: "image", filename: "sunset.png", contentType: "image/png" }), "sunset.png");
  assert.equal(suggestMediaFilename({ kind: "asset", assetId: "a1", mediaKind: "image", filename: "vacation", contentType: "image/webp" }), "vacation.webp");
  assert.equal(suggestMediaFilename({ kind: "asset", assetId: "a1", mediaKind: "image", filename: null, contentType: "image/jpeg" }), "photo-a1.jpg");
  assert.equal(suggestMediaFilename({ kind: "asset", assetId: "v9", mediaKind: "video", filename: "", contentType: "video/mp4" }), "video-v9.mp4");
  assert.equal(suggestMediaFilename({ kind: "asset", assetId: "s3", mediaKind: "sight", filename: null, contentType: "video/quicktime" }), "video-s3.mov");
  assert.equal(suggestMediaFilename({ kind: "asset", assetId: "f1", mediaKind: "file", filename: null, contentType: null }), "attachment");
  assert.equal(suggestMediaFilename({ kind: "asset", assetId: "f2", mediaKind: "file", filename: null, contentType: "application/pdf" }), "attachment.pdf");

  // Moments single photo, multi-photo numbering, regular video, and Channels video
  assert.equal(suggestMediaFilename({ kind: "moment", postId: "9981", mediaKind: "image", position: 0, total: 1 }), "moment-9981.jpg");
  assert.equal(suggestMediaFilename({ kind: "moment", postId: "9981", mediaKind: "image", position: 0, total: 4 }), "moment-9981-1.jpg");
  assert.equal(
    suggestMediaFilename({ kind: "moment", postId: "9981", mediaKind: "image", position: 3, total: 4, contentType: "image/png" }),
    "moment-9981-4.png",
  );
  assert.equal(suggestMediaFilename({ kind: "moment", postId: "7700", mediaKind: "video", position: 0, total: 1 }), "moment-7700.mp4");

  // Favorites Channels video filenames
  assert.equal(suggestMediaFilename({ kind: "favorite_channels", favoriteId: 16 }), "favorite-channels-16.mp4");
  assert.equal(suggestMediaFilename({ kind: "favorite_channels", favoriteId: 16, fallbackName: "Coastal Fog", contentType: "video/mp4" }), "Coastal Fog.mp4");
  assert.equal(suggestMediaFilename({ kind: "favorite_channels", favoriteId: 16, fallbackName: "clip.mov" }), "clip.mov");
});

test("saveMediaToDisk uses desktop_save_download on desktop, ticketed ?download=1 anchor on web, and bounded blob fallback on 404/405", async () => {
  // 1. Desktop path streams via saveDesktopContent without JS RAM buffering
  const desktopCalls = [];
  const desktopConn = {
    desktopId: "local",
    session: { client: {} },
  };
  const savedDesktop = await saveMediaToDisk({
    connection: desktopConn,
    accountId: "acc1",
    target: { kind: "moment", postId: "p1", index: 0, variant: "full" },
    filename: "moment-p1.mp4",
    isDesktop: true,
    saveDesktopContentFn: async (connId, path, name) => {
      desktopCalls.push({ connId, path, name });
      return true;
    },
  });
  assert.equal(savedDesktop, true);
  assert.deepEqual(desktopCalls, [{ connId: "local", path: "/v1/accounts/acc1/moments/p1/media/0/content?variant=full", name: "moment-p1.mp4" }]);

  // 2. Web path mints a ticket and triggers a streaming download anchor (preserving proxy prefix)
  const anchorDownloads = [];
  const ticketRequests = [];
  const webConn = {
    endpoint: "https://hub.example:6174",
    mediaStreamUrl: (path) => previewMediaUrl(path, "https://ui.example:8444", "/__hubs/home"),
    session: {
      client: {
        baseUrl: new URL("https://hub.example:6174/"),
        async createMediaTicket(accountId, input) {
          ticketRequests.push({ accountId, input });
          return {
            ticket: "t_1",
            url: `/v1/accounts/${accountId}/media/${input.assetId}/content?ticket=t_1`,
            expiresAt: "2026-12-10T16:00:00Z",
          };
        },
      },
    },
  };
  await saveMediaToDisk({
    connection: webConn,
    accountId: "acc1",
    target: { kind: "asset", assetId: "asset_7", representation: "original" },
    filename: "video-asset_7.mp4",
    isDesktop: false,
    triggerWebDownload: (href, filename) => anchorDownloads.push({ href, filename }),
  });
  assert.deepEqual(ticketRequests, [{ accountId: "acc1", input: { kind: "asset", assetId: "asset_7", representation: "original" } }]);
  assert.deepEqual(anchorDownloads, [
    {
      href: "https://ui.example:8444/__hubs/home/v1/accounts/acc1/media/asset_7/content?ticket=t_1&download=1&filename=video-asset_7.mp4",
      filename: "video-asset_7.mp4",
    },
  ]);

  // 3. Older hub without /media-tickets (404 request_failed) falls back to bounded mediaContent blob with NATIVE_MAX_SOURCE_BYTES
  const fallbackDownloads = [];
  const revoked = [];
  const mediaContentCalls = [];
  const legacyConn = {
    endpoint: "http://127.0.0.1:6174",
    session: {
      client: {
        baseUrl: new URL("http://127.0.0.1:6174/"),
        async request() {
          throw new NativeApiError(404, "request_failed");
        },
        async mediaContent(accountId, assetId, options) {
          mediaContentCalls.push({ accountId, assetId, options });
          return {
            bytes: new Uint8Array([1, 2, 3]),
            contentType: "video/mp4",
            etag: null,
            contentRange: null,
            sourceSha256: null,
            status: 200,
          };
        },
      },
    },
  };
  await saveMediaToDisk({
    connection: legacyConn,
    accountId: "acc1",
    target: { kind: "asset", assetId: "big_vid", representation: "original" },
    filename: "clip",
    isDesktop: false,
    triggerWebDownload: (href, filename) => fallbackDownloads.push({ href, filename }),
    createObjectURL: () => "blob:legacy-1",
    revokeObjectURL: (url) => revoked.push(url),
    revokeDelayMs: 5,
  });
  assert.equal(mediaContentCalls.length, 1);
  assert.equal(mediaContentCalls[0].options.maxBytes, NATIVE_MAX_SOURCE_BYTES);
  assert.deepEqual(fallbackDownloads, [{ href: "blob:legacy-1", filename: "clip.mp4" }]);
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(revoked, ["blob:legacy-1"]);

  // 4. Real domain 404 (moment_not_found) is NOT swallowed into blob fallback
  assert.equal(isTicketEndpointUnsupported(new NativeApiError(404, "request_failed")), true);
  assert.equal(isTicketEndpointUnsupported(new NativeApiError(405, "method_not_allowed")), true);
  assert.equal(isTicketEndpointUnsupported(new NativeApiError(404, "moment_not_found")), false);
  assert.equal(isTicketEndpointUnsupported(new NativeApiError(404, "media_asset_not_found")), false);
  assert.equal(isTicketEndpointUnsupported(new NativeApiError(404, "favorite_not_found")), false);

  // 5. Favorites Channels target uses createMediaTicket on web and desktop_save_download on desktop
  const favTicketRequests = [];
  const favAnchorDownloads = [];
  const favWebConn = {
    endpoint: "https://hub.example:6174",
    session: {
      client: {
        baseUrl: new URL("https://hub.example:6174/"),
        async createMediaTicket(accountId, input) {
          favTicketRequests.push({ accountId, input });
          return {
            ticket: "t_fav16",
            url: `/v1/accounts/${accountId}/favorites/${input.favoriteId}/channels/content?variant=${input.variant ?? "full"}&ticket=t_fav16`,
            expiresAt: "2026-12-10T16:00:00Z",
          };
        },
      },
    },
  };
  await saveMediaToDisk({
    connection: favWebConn,
    accountId: "acc1",
    target: { kind: "favorite_channels", favoriteId: 16, variant: "full" },
    filename: "favorite-16.mp4",
    isDesktop: false,
    triggerWebDownload: (href, filename) => favAnchorDownloads.push({ href, filename }),
  });
  assert.deepEqual(favTicketRequests, [{ accountId: "acc1", input: { kind: "favorite_channels", favoriteId: 16, variant: "full" } }]);
  assert.deepEqual(favAnchorDownloads, [
    {
      href: "https://hub.example:6174/v1/accounts/acc1/favorites/16/channels/content?variant=full&ticket=t_fav16&download=1&filename=favorite-16.mp4",
      filename: "favorite-16.mp4",
    },
  ]);

  const resolvedFavStream = await resolveMediaStreamUrl(
    favWebConn,
    "acc1",
    { kind: "favorite_channels", favoriteId: 16, variant: "thumb" },
    { isDesktop: false },
  );
  assert.equal(resolvedFavStream.url, "https://hub.example:6174/v1/accounts/acc1/favorites/16/channels/content?variant=thumb&ticket=t_fav16");
});

test("downloadAllMomentMedia downloads multi-photo posts sequentially, spaces browser clicks, stops on desktop cancel, and reports partial failures", async () => {
  const post = {
    id: "m_42",
    media: [
      { index: 0, kind: "image", full: true },
      { index: 1, kind: "image", full: true },
      { index: 2, kind: "image", full: true },
    ],
  };

  const savedFiles = [];
  const pauses = [];
  const progressEvents = [];
  const result = await downloadAllMomentMedia({
    connection: { session: { client: {} } },
    accountId: "acc1",
    post,
    isDesktop: false,
    delayMs: 120,
    pauseFn: async (ms) => {
      pauses.push(ms);
    },
    onProgress: (p) => progressEvents.push(p),
    saveFn: async (opts) => {
      savedFiles.push({ filename: opts.filename, target: opts.target });
      if (opts.target?.kind === "moment" && opts.target.index === 1) {
        throw new NativeApiError(502, "moments_media_download_failed", true);
      }
      return true;
    },
  });

  assert.equal(result.saved, 2);
  assert.equal(result.cancelled, 0);
  assert.equal(result.failed.length, 1);
  assert.equal(result.failed[0].index, 1);
  assert.deepEqual(
    savedFiles.map((s) => s.filename),
    ["moment-m_42-1.jpg", "moment-m_42-2.jpg", "moment-m_42-3.jpg"],
  );
  assert.deepEqual(pauses, [120, 120]);
  assert.equal(progressEvents.at(-1)?.completed, 3);

  // Desktop Save dialog cancellation stops prompting further dialogs
  const desktopAttempts = [];
  const cancelledResult = await downloadAllMomentMedia({
    connection: { desktopId: "local", session: { client: {} } },
    accountId: "acc1",
    post,
    isDesktop: true,
    saveFn: async (opts) => {
      desktopAttempts.push(opts.filename);
      return opts.filename === "moment-m_42-1.jpg";
    },
  });
  assert.equal(cancelledResult.saved, 1);
  assert.equal(cancelledResult.cancelled, 1);
  assert.deepEqual(desktopAttempts, ["moment-m_42-1.jpg", "moment-m_42-2.jpg"]);
});

test("useMediaStreamUrl resolves desktop loopback proxy synchronously, web ticket URLs with retry, and legacy 404 blob fallback with cleanup", async () => {
  // Desktop synchronous resolution via loopback HTTP streaming proxy
  const desktopConn = { desktopId: "conn-mac", desktopMediaStreamBaseUrl: TEST_PROXY_BASE, session: { client: {} } };
  const desktopHook = await mountHook(
    () => useMediaStreamUrl(desktopConn, "acc1", { kind: "moment", postId: "p9", index: 0, variant: "full" }, { isDesktop: true }),
    {},
  );
  assert.equal(desktopHook.current().loading, false);
  assert.equal(desktopHook.current().url, `${TEST_PROXY_BASE}/v1/accounts/acc1/moments/p9/media/0/content?variant=full&connectionId=conn-mac`);
  await desktopHook.unmount();

  // Web ticket URL + retry mints a fresh ticket
  let ticketSeq = 0;
  const webConn = {
    endpoint: "https://hub.example:6174",
    mediaStreamUrl: (path) => previewMediaUrl(path, "https://ui.example:8444", "/__hubs/lab"),
    session: {
      client: {
        baseUrl: new URL("https://hub.example:6174/"),
        async request(path, init) {
          assert.equal(path, "v1/accounts/acc1/media-tickets");
          assert.equal(init.method, "POST");
          ticketSeq += 1;
          if (ticketSeq === 1) throw new NativeApiError(503, "moments_request_failed", true);
          return {
            ticket: `tok_${ticketSeq}`,
            url: `/v1/accounts/acc1/moments/p9/media/0/content?ticket=tok_${ticketSeq}`,
            expiresAt: "2026-12-10T16:00:00Z",
          };
        },
      },
    },
  };
  const webHook = await mountHook(
    () => useMediaStreamUrl(webConn, "acc1", { kind: "moment", postId: "p9", index: 0, variant: "full" }, { isDesktop: false }),
    {},
  );
  assert.equal(webHook.current().url, "");
  assert.equal(webHook.current().retryable, true);
  assert.ok(webHook.current().error.length > 0);

  await webHook.flush(async () => {
    webHook.current().retry();
  });
  assert.equal(webHook.current().error, "");
  assert.equal(webHook.current().url, "https://ui.example:8444/__hubs/lab/v1/accounts/acc1/moments/p9/media/0/content?ticket=tok_2");
  assert.equal(webHook.current().isTicketed, true);
  assert.equal(webHook.current().expiresAt, "2026-12-10T16:00:00Z");
  await webHook.unmount();

  assert.equal(computeTicketRenewalDelayMs(null, 1_000_000), null);
  assert.equal(computeTicketRenewalDelayMs("invalid", 1_000_000), null);
  assert.equal(computeTicketRenewalDelayMs(new Date(1_000_000 + 30 * 60_000).toISOString(), 1_000_000, 120_000), 28 * 60_000);
  // Already-expired or within lead window (e.g. client clock skew ahead of server) skips proactive loop.
  assert.equal(computeTicketRenewalDelayMs(new Date(1_000_000 + 30_000).toISOString(), 1_000_000, 120_000), null);
  assert.equal(computeTicketRenewalDelayMs(new Date(1_000_000 - 10_000).toISOString(), 1_000_000, 120_000), null);

  // Legacy 404 fallback revokes blob URL cleanly on unmount
  const revoked = [];
  const legacyConn = {
    endpoint: "http://127.0.0.1:6174",
    session: {
      client: {
        baseUrl: new URL("http://127.0.0.1:6174/"),
        async request() {
          throw new NativeApiError(404, "request_failed");
        },
        async momentMediaContent(_account, _postId, _index, opts) {
          assert.equal(opts.maxBytes, NATIVE_MAX_SOURCE_BYTES);
          return {
            bytes: new Uint8Array([0, 0, 0, 24]),
            contentType: "video/mp4",
          };
        },
      },
    },
  };
  const fallbackHook = await mountHook(
    () =>
      useMediaStreamUrl(
        legacyConn,
        "acc1",
        { kind: "moment", postId: "p9", index: 0, variant: "full" },
        {
          isDesktop: false,
          createObjectURL: () => "blob:stream-fallback-1",
          revokeObjectURL: (url) => revoked.push(url),
        },
      ),
    {},
  );
  assert.equal(fallbackHook.current().url, "blob:stream-fallback-1");
  await fallbackHook.unmount();
  assert.deepEqual(revoked, ["blob:stream-fallback-1"]);

  // Direct resolveMediaStreamUrl also works for unavailable error propagation without "too big"
  const unavailConn = {
    session: {
      client: {
        async createMediaTicket() {
          throw new NativeApiError(404, "moment_media_unavailable", false);
        },
      },
    },
  };
  await assert.rejects(
    () => resolveMediaStreamUrl(unavailConn, "acc1", { kind: "moment", postId: "p9", index: 0, variant: "full" }, { isDesktop: false }),
    (err) => err instanceof NativeApiError && err.code === "moment_media_unavailable",
  );

  // Desktop mode with absent or invalid desktopMediaStreamBaseUrl falls back cleanly to ticketed streaming (never throws in render)
  for (const badBase of [undefined, "https://evil.example:49152/deadbeef", "not-a-url"]) {
    let ticketCalls = 0;
    const desktopFallbackConn = {
      desktopId: "local",
      desktopMediaStreamBaseUrl: badBase,
      endpoint: "http://127.0.0.1:6174",
      session: {
        client: {
          baseUrl: new URL("http://127.0.0.1:6174/"),
          async createMediaTicket() {
            ticketCalls += 1;
            return {
              ticket: "t_fb",
              url: "/v1/accounts/acc1/media/v1/content?ticket=t_fb",
              expiresAt: "2026-12-10T16:00:00Z",
            };
          },
        },
      },
    };
    const resolved = await resolveMediaStreamUrl(desktopFallbackConn, "acc1", { kind: "asset", assetId: "v1" }, { isDesktop: true });
    assert.equal(resolved.url, "http://127.0.0.1:6174/v1/accounts/acc1/media/v1/content?ticket=t_fb");
    assert.equal(ticketCalls, 1);

    const hook = await mountHook(() => useMediaStreamUrl(desktopFallbackConn, "acc1", { kind: "asset", assetId: "v1" }, { isDesktop: true }), {});
    assert.equal(hook.current().url, "http://127.0.0.1:6174/v1/accounts/acc1/media/v1/content?ticket=t_fb");
    assert.equal(hook.current().error, "");
    await hook.unmount();
  }
});

test("MomentPostCard overflow menu model exposes Download photo, Download video, and Download all consistently in feed and detail", () => {
  const textPost = { media: [] };
  const singlePhoto = { media: [{ index: 0, kind: "image", full: true }] };
  const multiPhoto = {
    media: [
      { index: 0, kind: "image", full: true },
      { index: 1, kind: "image", full: true },
      { index: 2, kind: "image", full: true },
    ],
  };
  const videoPost = { media: [{ index: 0, kind: "video", full: true }] };
  const channelsVideoPost = { media: [{ index: 0, kind: "video", full: true }] };
  const shareCardCover = { media: [{ index: 0, kind: "image", full: false }] };

  // Text post in detail mode for another user needs no overflow menu; all media posts ALWAYS have it.
  assert.equal(momentPostHasOverflowMenu(textPost, "detail", false), false);
  assert.equal(momentPostHasOverflowMenu(textPost, "detail", true), true);
  assert.equal(momentPostHasOverflowMenu(textPost, "feed", false), true);
  assert.equal(momentPostHasOverflowMenu(singlePhoto, "detail", false), true);
  assert.equal(momentPostHasOverflowMenu(multiPhoto, "detail", false), true);
  assert.equal(momentPostHasOverflowMenu(videoPost, "detail", false), true);
  assert.equal(momentPostHasOverflowMenu(channelsVideoPost, "detail", false), true);

  assert.equal(momentPostDownloadAction(textPost), null);
  assert.deepEqual(momentPostDownloadAction(singlePhoto), { kind: "single", mediaKind: "image" });
  assert.deepEqual(momentPostDownloadAction(multiPhoto), { kind: "all", count: 3 });
  assert.deepEqual(momentPostDownloadAction(videoPost), { kind: "single", mediaKind: "video" });
  assert.deepEqual(momentPostDownloadAction(channelsVideoPost), { kind: "single", mediaKind: "video" });

  assert.equal(momentMediaDownloadVariant(singlePhoto.media[0]), "full");
  assert.equal(momentMediaDownloadVariant(shareCardCover.media[0]), "thumb");
  assert.equal(momentMediaDownloadVariant(videoPost.media[0]), "full");

  // Unoffered full video (`full: false`) is never offered for overflow-menu download or Download all.
  const unofferedVideo = { media: [{ index: 0, kind: "video", full: false }] };
  assert.equal(momentPostDownloadAction(unofferedVideo), null);
  assert.equal(momentPostHasOverflowMenu(unofferedVideo, "detail", false), false);
});

test("sanitizeFilename caps UTF-8 byte length for CJK filenames and collapses double dots", () => {
  const longCjk = `${"中文文件名测试".repeat(25)}..backup.mp4`;
  const cleaned = sanitizeFilename(longCjk);
  assert.ok(cleaned.endsWith(".mp4"), `expected .mp4 suffix, got ${cleaned}`);
  assert.ok(!cleaned.includes(".."), `unexpected .. in ${cleaned}`);
  assert.ok(new TextEncoder().encode(cleaned).length <= 180);
});
