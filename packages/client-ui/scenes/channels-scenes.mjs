// Unified Channels card states across Chat, Moments, and Favorites: loading -> loaded,
// cover-failed retry, unavailable ("View in WeChat"), live, and shared lightbox playback.
import { readFile } from "node:fs/promises";
import { ACCOUNT } from "./accounts.mjs";
import { expectVideoStarted, standardWorld } from "./shared.mjs";

async function channelsComparisonWorld(sim) {
  return sim.snapshot("channels-comparison", async () => {
    const base = await standardWorld(sim);
    const { items } = await sim.seedFavorites({ includeMedia: true });
    const channelsVideo = items.find((item) => item.type === "channels" && item.source?.sourceId === "sim_seed_channels_video_1");
    if (!channelsVideo) throw new Error("Seeded favorites did not include sim_seed_channels_video_1");

    await sim.advance(60);
    const momentLivePost = await sim.momentPost({
      author: "sim_mei",
      text: "Tuning in for the acoustic set tonight.",
      share: {
        kind: "channels_live",
        title: "Late-night studio session & Q&A",
        source: "Studio Acoustic",
        item_id: "9001",
        live_status: "live",
      },
    });
    await sim.advance(60);
    const momentVideoPost = await sim.momentPost({
      author: "sim_daniel",
      text: "Caught the morning fog lifting over the coast.",
      share: {
        kind: "channels",
        title: "Fog rolling across the Marin headlands",
        source: "Coastal Trails",
        cover_art: "autumn",
        width: 1080,
        height: 1920,
        duration_seconds: 96,
        playable: true,
      },
    });
    await sim.momentFeedSettled(momentVideoPost);
    await sim.client.moments(ACCOUNT.id, { refresh: true });
    await sim.client.markMomentsRead(ACCOUNT.id);

    return {
      ...base,
      channelsVideoFavoriteId: String(channelsVideo.id),
      momentVideoPost,
      momentLivePost,
    };
  });
}

export const channelsScenes = [
  {
    name: "channels-card-states",
    route: "chat",
    description:
      "Comparison of unified Channels cards across Chat, Moments, and Favorites covering loading, loaded, cover-failed retry, unavailable, and live states.",
    viewports: ["desktop", "narrow"],
    setup: channelsComparisonWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      const cover = await readFile(new URL("./fixtures/channels-cover.jpg", import.meta.url));
      const videoMp4 = await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.mp4", import.meta.url));
      let releaseLoadingCover = null;
      let heldOnce = false;
      const coverHoldStarted = new Promise((resolve) => {
        page._channelsCoverHoldStarted = resolve;
      });
      page._waitChannelsCoverHold = coverHoldStarted;
      page._releaseChannelsCover = () => releaseLoadingCover?.();

      const ids = new Map();
      const assetsFor = (messageId, slot) => {
        if (slot === 0) {
          return [
            {
              id: "ch-state-cover-0",
              accountId: ACCOUNT.id,
              messageId,
              kind: "image",
              variant: "thumbnail",
              actualVariant: "thumbnail",
              state: "available",
              contentType: "image/jpeg",
              byteLength: cover.length,
              sha256: "d".repeat(64),
              filename: "channels-cover.jpg",
              expiresAt: null,
              reason: null,
              retryable: false,
              jobId: null,
              autoDownloadAllowed: true,
              contentUrl: `/v1/accounts/${ACCOUNT.id}/media/ch-state-cover-0/content`,
              officialWriteback: "unsupported",
            },
            {
              id: "ch-state-video-0",
              accountId: ACCOUNT.id,
              messageId,
              kind: "video",
              variant: "normal",
              actualVariant: "normal",
              state: "available",
              contentType: "video/mp4",
              byteLength: videoMp4.length,
              sha256: "e".repeat(64),
              filename: "channels-video.mp4",
              expiresAt: null,
              reason: null,
              retryable: true,
              jobId: null,
              autoDownloadAllowed: false,
              contentUrl: `/v1/accounts/${ACCOUNT.id}/media/ch-state-video-0/content`,
              officialWriteback: "unsupported",
            },
          ];
        }
        if (slot === 1) {
          return [
            {
              id: "ch-state-cover-1",
              accountId: ACCOUNT.id,
              messageId,
              kind: "image",
              variant: "thumbnail",
              actualVariant: null,
              state: "failed",
              contentType: null,
              byteLength: null,
              sha256: null,
              filename: "channels-cover.jpg",
              expiresAt: null,
              reason: "download_failed",
              retryable: true,
              jobId: null,
              autoDownloadAllowed: false,
              contentUrl: null,
              officialWriteback: "unsupported",
            },
          ];
        }
        if (slot === 2) {
          return [
            {
              id: "ch-state-cover-2",
              accountId: ACCOUNT.id,
              messageId,
              kind: "image",
              variant: "thumbnail",
              actualVariant: "thumbnail",
              state: "available",
              contentType: "image/jpeg",
              byteLength: cover.length,
              sha256: "f".repeat(64),
              filename: "channels-cover.jpg",
              expiresAt: null,
              reason: null,
              retryable: false,
              jobId: null,
              autoDownloadAllowed: true,
              contentUrl: `/v1/accounts/${ACCOUNT.id}/media/ch-state-cover-2/content`,
              officialWriteback: "unsupported",
            },
          ];
        }
        return [];
      };

      await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const data = await response.json();
        const slots = [
          {
            type: 49,
            appMessageType: 51,
            body: "[Channels video] Coastal Trails: Fog rolling across the Marin headlands",
            link: { title: null, url: null, description: "Fog rolling across the Marin headlands", sourceName: "Coastal Trails", durationSeconds: 96 },
            summary: null,
          },
          {
            type: 49,
            appMessageType: 51,
            body: "[Channels video] Mountain Dispatch: Cover download failed sample",
            link: { title: null, url: null, description: "Ridge weather update", sourceName: "Mountain Dispatch", durationSeconds: 74 },
            summary: null,
          },
          {
            type: 49,
            appMessageType: 51,
            body: "[Channels video] Studio Notes: Archived highlight reel",
            link: { title: null, url: null, description: "Archived highlight reel", sourceName: "Studio Notes", durationSeconds: 135 },
            summary: null,
          },
          {
            type: 49,
            appMessageType: 63,
            body: "[Channels Live] Studio Acoustic: Late-night studio session & Q&A",
            link: null,
            summary: { kind: "channels_live", title: "Late-night studio session & Q&A", hostName: "Studio Acoustic", liveStatus: "live" },
          },
        ];
        data.items = data.items.map((message, index) => {
          const offset = index - Math.max(0, data.items.length - slots.length);
          if (offset < 0 || offset >= slots.length) return message;
          ids.set(message.id, offset);
          return { ...message, quote: null, ...slots[offset] };
        });
        await route.fulfill({ response, json: data });
      });

      await page.route(/\/media\/lookup$/, async (route) => {
        const { messageIds } = route.request().postDataJSON();
        if (!messageIds.some((id) => ids.has(id))) return route.fallback();
        const response = await route.fetch();
        const data = response.ok() ? await response.json() : { items: messageIds.map((messageId) => ({ messageId, assets: [], error: null })) };
        data.items = data.items.map((item) =>
          ids.has(item.messageId) ? { messageId: item.messageId, assets: assetsFor(item.messageId, ids.get(item.messageId)), error: null } : item,
        );
        await route.fulfill({ json: data });
      });

      await page.route(/\/messages\/[^/]+\/media(?:\?.*)?$/, async (route) => {
        const messageId = decodeURIComponent(new URL(route.request().url()).pathname.split("/").at(-2));
        if (!ids.has(messageId)) return route.fallback();
        await route.fulfill({ json: { items: assetsFor(messageId, ids.get(messageId)) } });
      });

      await page.route(/\/media\/ch-state-cover-0\/content(?:\?.*)?$/, async (route) => {
        if (!heldOnce) {
          heldOnce = true;
          page._channelsCoverHoldStarted?.();
          await new Promise((resolve) => {
            releaseLoadingCover = resolve;
          });
        }
        await route.fulfill({ body: cover, contentType: "image/jpeg" });
      });

      await page.route(/\/media\/ch-state-cover-2\/content(?:\?.*)?$/, (route) => route.fulfill({ body: cover, contentType: "image/jpeg" }));
      await page.route(/\/media\/ch-state-video-0\/content(?:\?.*)?$/, (route) =>
        route.fulfill({ body: videoMp4, contentType: "video/mp4", headers: { "accept-ranges": "bytes" } }),
      );
    },
    ready: async ({ page, expect }) => {
      // Hold card 0's cover on initial load to assert the unified loading placeholder & spinner before releasing.
      await page._waitChannelsCoverHold;
      const playableCard = page.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" });
      await expect(playableCard).toBeVisible();
      await expect(playableCard.locator(".shared-link-art .media-frame.is-loading")).toBeVisible();
      await expect(playableCard.locator(".shared-link-art .media-frame-spinner")).toBeVisible();
      await expect(playableCard.locator(".shared-link-play")).toHaveCount(0);

      page._releaseChannelsCover();
      await expect(playableCard.locator(".shared-link-art img")).toBeVisible();
      await expect(playableCard.locator(".shared-link-play")).toBeVisible();
      await expect(playableCard.locator(".shared-link-duration")).toHaveText("1:36");
      await expect(page.locator(".shared-link-art-failed")).toBeVisible();
      await expect(page.locator(".shared-link-retry")).toBeVisible();
      await expect(page.locator(".channels-video-card.is-unavailable").getByText("View in WeChat").first()).toBeVisible();
      await expect(page.locator(".summary-channels-live")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      // 1. Measure Chat card art geometry and verify shared MediaLightbox + StreamingVideo playback.
      const chatCard = page.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" });
      const chatArtBox = await chatCard.locator(".shared-link-art").boundingBox();
      expect(chatArtBox).not.toBeNull();

      await chatCard.click();
      const chatLightbox = page.getByRole("dialog");
      await expect(chatLightbox).toBeVisible();
      await expect(chatLightbox.getByRole("button", { name: "Full screen" })).toBeVisible();
      await expect(chatLightbox.getByRole("button", { name: "Download" })).toBeVisible();
      await expectVideoStarted(chatLightbox.locator("video"), expect);
      await page.keyboard.press("Escape");
      await expect(chatLightbox).toBeHidden();

      const chatHash = await page.evaluate(() => location.hash);
      const serverPrefix = chatHash.split("/").slice(0, 3).join("/");

      // 2. Navigate to Moments and verify identical card art box geometry & live card.
      await page.evaluate((hash) => {
        location.hash = hash;
      }, `${serverPrefix}/moments`);
      const momentCard = page.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" });
      await expect(momentCard).toBeVisible();
      await expect(momentCard.locator(".shared-link-art img")).toBeVisible();
      await expect(momentCard.locator(".shared-link-duration")).toHaveText("1:36");
      const momentArtBox = await momentCard.locator(".shared-link-art").boundingBox();
      expect(Math.abs(momentArtBox.width - chatArtBox.width)).toBeLessThanOrEqual(1);
      expect(Math.abs(momentArtBox.height - chatArtBox.height)).toBeLessThanOrEqual(2);
      await expect(page.locator(".summary-channels-live")).toBeVisible();

      // 3. Navigate to Favorites Channels item and verify identical card art box geometry & MediaLightbox playback.
      await page.evaluate((hash) => {
        location.hash = hash;
      }, `${serverPrefix}/favorites/${world.channelsVideoFavoriteId}`);
      const favCard = page.locator(".fav-detail-card button.channels-video-card");
      await expect(favCard).toBeVisible();
      await expect(favCard.locator(".shared-link-art img")).toBeVisible();
      await expect(favCard.locator(".shared-link-duration")).toHaveText("1:36");
      const favArtBox = await favCard.locator(".shared-link-art").boundingBox();
      expect(Math.abs(favArtBox.width - chatArtBox.width)).toBeLessThanOrEqual(1);
      expect(Math.abs(favArtBox.height - chatArtBox.height)).toBeLessThanOrEqual(2);

      // 4. Return to the Chat 4-state Channels comparison view for the visual review screenshot.
      await page.evaluate((hash) => {
        location.hash = hash;
      }, chatHash);
      await expect(
        page.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" }).locator(".shared-link-art img"),
      ).toBeVisible();
      await expect(page.locator(".shared-link-art-failed")).toBeVisible();
      await expect(page.locator(".summary-channels-live")).toBeVisible();
    },
  },
];
