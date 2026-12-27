import { ACCOUNT } from "./accounts.mjs";
import { assertLightboxCentered, expectVideoStarted } from "./shared.mjs";

/**
 * Seeds a Moments-rich world with single-photo hero, multi-photo collage, video,
 * editorial/compact shared cards, likes, threaded comments, own-album posts, and
 * a friend album visibility notice.
 */
export function momentsWorld(sim) {
  return sim.snapshot("moments", seedMomentsWorld);
}

async function seedMomentsWorld(sim) {
  await sim.addAccount(ACCOUNT);
  await sim.signIn(ACCOUNT);
  await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);

  // Own post for My Album
  await sim.advance(60);
  const ownPost = await sim.momentPost({
    text: "Early coffee before heading out to the studio.",
    location: { name: "Ferry Building", city: "San Francisco" },
    media: [{ kind: "image", art: "coffee", width: 960, height: 640 }],
  });
  await sim.momentAction({ post: ownPost, from: "sim_mei", kind: "like" });

  // Editorial article card
  await sim.advance(90);
  await sim.momentPost({
    author: "sim_daniel",
    text: "Worth reading over the weekend.",
    share: {
      kind: "article",
      title: "Designing calm software for everyday communication",
      source: "Field Notes",
      url: "https://example.org/calm-software",
      cover_art: "editorial",
    },
  });

  // Compact link & Channels cards
  await sim.advance(60);
  await sim.momentPost({
    author: "sim_mei",
    text: "Bookmarking this trail map for Saturday.",
    share: {
      kind: "link",
      title: "Marin Headlands Coastal Loop — Map & Elevation",
      source: "example.org",
      url: "https://example.org/trails/marin-loop",
    },
  });

  await sim.advance(60);
  const channelsLivePost = await sim.momentPost({
    author: "sim_daniel",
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
  const channelsVideoPost = await sim.momentPost({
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

  // Video post
  await sim.advance(90);
  const videoPost = await sim.momentPost({
    author: "sim_mei",
    text: "Harbor ferry crossing at dusk.",
    location: { name: "Sausalito Ferry Pier" },
    media: [{ kind: "video", art: "harbor", width: 960, height: 540, duration_seconds: 21 }],
  });
  await sim.momentAction({ post: videoPost, from: "sim_daniel", kind: "like" });

  // Multi-photo collage (5 photos -> asymmetric 3-up with +2 overlay)
  await sim.advance(120);
  const collagePost = await sim.momentPost({
    author: "sim_daniel",
    text: "Morning light through the redwoods after yesterday's rain.",
    location: { name: "Muir Woods" },
    media: [
      { kind: "image", art: "forest", width: 960, height: 640 },
      { kind: "image", art: "coffee", width: 960, height: 640 },
      { kind: "image", art: "bench", width: 960, height: 640 },
      { kind: "image", art: "harbor", width: 960, height: 640 },
      { kind: "image", art: "sunset", width: 960, height: 640 },
    ],
  });
  await sim.momentAction({ post: collagePost, from: "sim_mei", kind: "like" });

  // Hero 1-photo post (newest in feed, also opened in moments-post-detail)
  await sim.advance(180);
  const heroPost = await sim.momentPost({
    author: "sim_mei",
    text: "Golden hour over the ridge before the fog rolled back in. Everything stayed quiet for twenty minutes.",
    location: { name: "Marin Headlands" },
    media: [{ kind: "image", art: "sunset", width: 960, height: 600 }],
  });
  await sim.momentAction({ post: heroPost, from: "sim_daniel", kind: "like" });
  await sim.likeMoment(heroPost);
  const firstComment = await sim.momentAction({
    post: heroPost,
    from: "sim_daniel",
    kind: "comment",
    text: "That sky color is unreal — which lookout was this?",
  });
  await sim.advance(30);
  await sim.momentAction({
    post: heroPost,
    from: "sim_mei",
    kind: "comment",
    text: "Hawk Hill just past the upper bend!",
    replyTo: firstComment.commentId,
    imageCount: 1,
  });
  await sim.advance(30);
  await sim.commentMoment(heroPost, "Adding this spot to our weekend route.");

  // Friend album visibility footer on Mei Chen's album
  await sim.momentAlbumNotice("sim_mei", "Only posts from the last 6 months are visible");

  // Warm the feed and friend album caches on the hub and wait for synced notices so initial loads are deterministic.
  await sim.momentNoticesSettled(6);
  await sim.momentFeedSettled(heroPost);
  await sim.client.moments(ACCOUNT.id, { refresh: true });
  await sim.client.moments(ACCOUNT.id, { author: "sim_mei", refresh: true });
  await sim.client.markMomentsRead(ACCOUNT.id);

  return {
    mei: "sim_mei",
    daniel: "sim_daniel",
    heroPost,
    collagePost,
    videoPost,
    ownPost,
    channelsVideoPost,
    channelsLivePost,
  };
}

/** Seeds an own-album world with 3 own posts where the oldest post is pinned. */
export function momentsPinnedWorld(sim) {
  return sim.snapshot("moments-own-album-pinned", async () => {
    const base = await seedMomentsWorld(sim);
    const profile = await sim.client.ownProfile(ACCOUNT.id, { refresh: true });
    await sim.advance(3600);
    const secondOwn = await sim.momentPost({
      text: "Afternoon notebook sketches and pour-over coffee.",
      media: [{ kind: "image", art: "bench", width: 960, height: 640 }],
    });
    await sim.advance(3600);
    const thirdOwn = await sim.momentPost({
      text: "Clear winter light down at the harbor after work.",
      media: [{ kind: "image", art: "harbor", width: 960, height: 640 }],
    });
    await sim.client.setMomentPinned(ACCOUNT.id, base.ownPost, true);
    await sim.client.moments(ACCOUNT.id, { author: profile.username, refresh: true });
    await sim.client.moments(ACCOUNT.id, { author: profile.username, pinned: true, refresh: true });
    return { ...base, ownUsername: profile.username, pinnedPost: base.ownPost, secondOwn, thirdOwn };
  });
}

/**
 * Seeds a focused Moments world highlighting a playable Channels video card
 * (with cover art, author, title, and 1:36 duration) and a Channels live card.
 */
function momentsChannelsWorld(sim) {
  return sim.snapshot("moments-channels", seedMomentsChannelsWorld);
}

async function seedMomentsChannelsWorld(sim) {
  await sim.addAccount(ACCOUNT);
  await sim.signIn(ACCOUNT);
  await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);

  await sim.advance(60);
  const channelsLivePost = await sim.momentPost({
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
  const channelsVideoPost = await sim.momentPost({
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

  await sim.momentFeedSettled(channelsVideoPost);
  await sim.client.moments(ACCOUNT.id, { refresh: true });
  await sim.client.markMomentsRead(ACCOUNT.id);

  return { channelsVideoPost, channelsLivePost };
}

/**
 * Seeds a focused world for the Moments Notifications screen with both an
 * earlier read notice on a text post (icon fallback) and fresh unread like,
 * comment, and reply notices on photo and video posts.
 */
function momentsNoticesWorld(sim) {
  return sim.snapshot("moments-notices", seedMomentsNoticesWorld);
}

async function seedMomentsNoticesWorld(sim) {
  await sim.addAccount(ACCOUNT);
  await sim.signIn(ACCOUNT);
  await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);

  // Earlier text-only post with a notice that is already marked read.
  await sim.advance(60);
  const textPost = await sim.momentPost({
    text: "Quiet afternoon walk around the neighborhood before sunset.",
  });
  await sim.advance(60);
  await sim.momentAction({ post: textPost, from: "sim_daniel", kind: "like" });
  await sim.momentNoticesSettled(1);
  await sim.client.markMomentNoticesRead(ACCOUNT.id);

  // Own photo post receiving fresh unread like + comment notices.
  await sim.advance(120);
  const ownPost = await sim.momentPost({
    text: "Early coffee before heading out to the studio.",
    location: { name: "Ferry Building", city: "San Francisco" },
    media: [{ kind: "image", art: "coffee", width: 960, height: 640 }],
  });
  await sim.advance(60);
  await sim.momentAction({ post: ownPost, from: "sim_mei", kind: "like" });
  await sim.advance(30);
  await sim.momentAction({
    post: ownPost,
    from: "sim_daniel",
    kind: "comment",
    text: "That morning pour-over looks great — save me a cup!",
  });

  // Video post with an unread reply notice.
  await sim.advance(60);
  const videoPost = await sim.momentPost({
    author: "sim_mei",
    text: "Harbor ferry crossing at dusk.",
    location: { name: "Sausalito Ferry Pier" },
    media: [{ kind: "video", art: "harbor", width: 960, height: 540, duration_seconds: 21 }],
  });
  await sim.advance(30);
  const ownCommentId = await sim.commentMoment(videoPost, "Catching the late ferry back.");
  await sim.advance(30);
  await sim.momentAction({
    post: videoPost,
    from: "sim_mei",
    kind: "comment",
    text: "Meet you by the north pier when you land!",
    replyTo: Number(ownCommentId),
  });

  await sim.momentNoticesSettled(4);
  await sim.momentFeedSettled(videoPost);
  await sim.client.moments(ACCOUNT.id, { refresh: true });
  await sim.client.markMomentsRead(ACCOUNT.id);

  return { ownPost, videoPost, textPost };
}

export const momentsScenes = [
  {
    name: "moments-feed",
    route: "moments",
    description: "The Moments feed showing a hero photo post, a multi-photo collage, video, shared cards, likes, and comment previews.",
    viewports: ["desktop", "narrow"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
      await expect(page.getByText("Morning light through the redwoods after yesterday's rain.", { exact: false })).toBeVisible();
      await expect(page.getByRole("button", { name: "View all 3 comments" })).toBeVisible();
      const heroImg = page.locator(`[data-moment-id="${world.heroPost}"] .moments-photos-single img`);
      await expect(heroImg).toBeVisible();
      expect(await heroImg.evaluate((el) => getComputedStyle(el).objectFit)).toBe("contain");
      const videoCard = page.locator(`[data-moment-id="${world.videoPost}"] .moments-video`);
      await expect(videoCard.getByRole("button", { name: "Download" })).toBeVisible();
      await expect(videoCard.getByRole("button", { name: "Open video in lightbox" })).toBeVisible();
    },
  },
  {
    name: "moments-album",
    route: "moment-album",
    description: "A friend's Moments album with cover header, Message action, post cards, and the server visibility footer.",
    viewports: ["desktop", "narrow"],
    setup: momentsWorld,
    target: (world) => ({ account: ACCOUNT.id, username: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Message" })).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
      await expect(page.getByText("Only posts from the last 6 months are visible")).toBeVisible();
    },
  },
  {
    name: "moments-notices",
    route: "moment-notices",
    description: "The Moments Notifications screen with unread badge, All and Unread filters, Mark all read action, and like, comment, and reply rows.",
    viewports: ["desktop", "narrow"],
    setup: momentsNoticesWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Notifications" })).toBeVisible();
      await expect(page.getByText("That morning pour-over looks great — save me a cup!")).toBeVisible();
      await expect(page.getByText("Meet you by the north pier when you land!")).toBeVisible();
      await expect(page.getByRole("button", { name: "Mark all read" })).toBeEnabled();
      await expect(page.getByRole("button", { name: "Moments, 3 unread notifications" })).toBeVisible();
    },
  },
  {
    name: "moments-post-detail",
    route: "moment-detail",
    description: "A single Moments post in detail view with hero photo, likes list, threaded comments, own-comment delete, and reply bar.",
    viewports: ["desktop"],
    setup: momentsWorld,
    target: (world) => ({ account: ACCOUNT.id, postId: world.heroPost }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Post" })).toBeVisible();
      await expect(page.getByText("Hawk Hill just past the upper bend!")).toBeVisible();
      await expect(page.getByText("[Photo]")).toBeVisible();
      await expect(page.getByRole("button", { name: "Delete comment" })).toBeVisible();
      await expect(page.getByPlaceholder(/Add a comment/)).toBeVisible();
    },
  },
  {
    name: "moments-reply-focus",
    route: "moment-detail",
    description: "The focused reply bar in dark mode with a draft comment and an enabled Send button.",
    viewports: ["desktop", "narrow"],
    setup: momentsWorld,
    target: (world) => ({ account: ACCOUNT.id, postId: world.ownPost }),
    prepare: async ({ page }) => page.emulateMedia({ colorScheme: "dark" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("No comments yet")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const bar = page.locator(".moments-reply-bar");
      const input = bar.getByRole("textbox");
      const send = bar.getByRole("button", { name: "Send" });
      const idleBorder = await bar.evaluate((el) => getComputedStyle(el).borderTopColor);
      await input.fill("Great start to the day!");
      await input.press("Tab");
      await expect(send).toBeFocused();
      await expect(send).not.toHaveCSS("outline-style", "none");
      await send.press("Shift+Tab");
      await expect(input).toBeFocused();
      await input.press("End");
      await bar.evaluate((el) => el.scrollIntoView({ block: "center" }));
      await expect(bar).toBeInViewport({ ratio: 1 });
      await expect(bar).not.toHaveCSS("border-top-color", idleBorder);
      await expect(input).toHaveCSS("outline-style", "none");
    },
  },
  {
    name: "moments-composer",
    route: "moments",
    description: "The expanded Moments composer dialog with prefilled article fields, caption, visibility, and mentions over the Moments feed.",
    viewports: ["desktop", "narrow"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      await expect(page.getByRole("button", { name: "New post" })).toBeVisible();
      await expect(page.getByText("Early coffee before heading out to the studio.")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      // Verify own post menu offers Delete and opens the confirmation dialog (then cancel cleanly).
      const ownCard = page.locator(`[data-moment-id="${world.ownPost}"]`);
      await ownCard.getByRole("button", { name: "Post actions" }).click();
      await expect(ownCard.getByRole("menuitem", { name: "View post" })).toBeVisible();
      await ownCard.getByRole("menuitem", { name: "Delete" }).click();
      const deleteDialog = page.getByRole("dialog", { name: "Delete this moment?" });
      await expect(deleteDialog).toBeVisible();
      await expect(deleteDialog.getByText("It will be removed from your album and everyone’s feed.")).toBeVisible();
      await deleteDialog.getByRole("button", { name: "Cancel" }).click();
      await expect(deleteDialog).toBeHidden();

      // Verify a friend's post menu does not expose Delete.
      const friendCard = page.locator(`[data-moment-id="${world.heroPost}"]`);
      await friendCard.getByRole("button", { name: "Post actions" }).click();
      await expect(friendCard.getByRole("menuitem", { name: "View post" })).toBeVisible();
      await expect(friendCard.getByRole("menuitem", { name: "Delete" })).toHaveCount(0);
      await page.keyboard.press("Escape");

      // Scroll feed back to the top so the backdrop behind the modal is deterministic.
      await page.locator(".moments-scroll").evaluate((el) => el.scrollTo(0, 0));

      // Open the expanded composer in Article mode from the inline prompt card.
      await page.locator(".moments-prompt-card").getByRole("button", { name: "Article" }).click();
      const composer = page.getByRole("dialog", { name: "New moment" });
      await expect(composer).toBeVisible();
      await composer.getByPlaceholder("Say something about this…").fill("Worth sharing with the weekend hiking crew.");
      await composer.getByLabel("Title").fill("Designing calm software for everyday communication");
      await composer.getByLabel("Link URL").fill("https://mp.weixin.qq.com/s/calm-software");
      await composer.getByLabel("Official Account (optional)").fill("Field Notes");

      // Select one friend mention to display the active mention pill & chip.
      await composer.getByRole("button", { name: "Mention" }).click();
      await composer.getByRole("button", { name: /Mei Chen/ }).click();
      await composer.getByRole("button", { name: "Done" }).click();
      await expect(composer.getByRole("button", { name: "Mention (1/10)" })).toBeVisible();
      await expect(composer.getByRole("button", { name: "Post", exact: true })).toBeEnabled();
    },
  },
  {
    name: "moments-delete-own-post",
    route: "moments",
    coveredBy: "moments-feed",
    description: "Own-post deletion confirms via modal dialog, calls the simulator delete route, and removes the post from the feed.",
    viewports: ["desktop"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Early coffee before heading out to the studio.")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const ownCard = page.locator(`[data-moment-id="${world.ownPost}"]`);
      await ownCard.getByRole("button", { name: "Post actions" }).click();
      await ownCard.getByRole("menuitem", { name: "Delete" }).click();
      const deleteDialog = page.getByRole("dialog", { name: "Delete this moment?" });
      await expect(deleteDialog).toBeVisible();
      await deleteDialog.getByRole("button", { name: "Delete" }).click();
      await expect(deleteDialog).toBeHidden();
      await expect(page.locator(`[data-moment-id="${world.ownPost}"]`)).toHaveCount(0);
    },
  },
  {
    name: "moments-channels",
    route: "moments",
    description:
      "Moments feed showcasing a playable Channels video card with cover art, play overlay, and 1:36 duration pill alongside a Channels live stream card.",
    viewports: ["desktop", "narrow"],
    setup: momentsChannelsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      const videoPost = page.locator(`[data-moment-id="${world.channelsVideoPost}"]`);
      const videoCard = videoPost.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" });
      await expect(videoCard).toBeVisible();
      await expect(videoCard.locator(".shared-link-play")).toBeVisible();
      await expect(videoCard.locator(".shared-link-duration")).toHaveText("1:36");
      await expect(videoCard.getByText("WeChat Channels · Coastal Trails")).toBeVisible();
      const coverImg = videoCard.locator(".shared-link-art img");
      await expect(coverImg).toBeVisible();
      await expect(coverImg).toHaveJSProperty("complete", true);
      const naturalWidth = await coverImg.evaluate((img) => img.naturalWidth);
      expect(naturalWidth).toBeGreaterThan(0);

      const livePost = page.locator(`[data-moment-id="${world.channelsLivePost}"]`);
      const liveCard = livePost.locator(".summary-channels-live");
      await expect(liveCard).toBeVisible();
      await expect(liveCard.locator(".summary-live-dot")).toBeVisible();
      await expect(liveCard.getByText("Studio Acoustic")).toBeVisible();
      await expect(liveCard.getByText("Late-night studio session & Q&A")).toBeVisible();
      await expect(liveCard.getByText("Channels Live")).toBeVisible();
      await expect(page.getByRole("button", { name: "Load older posts" })).toHaveCount(0);
    },
    actions: async ({ page, expect, world }) => {
      const videoPost = page.locator(`[data-moment-id="${world.channelsVideoPost}"]`);
      await videoPost.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" }).click();
      const lightbox = page.getByRole("dialog");
      await expect(lightbox).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Download" })).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Full screen" })).toBeVisible();
      await expect(lightbox.locator(".photo-thumbnails")).toHaveCount(0);
      await expect(lightbox.locator(".photo-previous, .photo-next")).toHaveCount(0);
      const videoEl = lightbox.locator("video.moments-lightbox-video");
      await expectVideoStarted(videoEl, expect);
      await assertLightboxCentered(lightbox, videoEl, expect);
      await page.keyboard.press("Escape");
      await expect(lightbox).toBeHidden();
      await page.evaluate(() => {
        if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
      });
    },
  },
  {
    name: "moments-viewer-portrait-video",
    route: "moments",
    description:
      "Phone-width full-screen viewer playing a single portrait Channels video: centered, clear of the header, with Download and Full screen and no filmstrip or arrows.",
    viewports: ["narrow"],
    setup: momentsChannelsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`[data-moment-id="${world.channelsVideoPost}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const videoPost = page.locator(`[data-moment-id="${world.channelsVideoPost}"]`);
      await videoPost.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" }).click();
      const lightbox = page.getByRole("dialog");
      await expect(lightbox).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Download" })).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Full screen" })).toBeVisible();
      await expect(lightbox.locator(".photo-thumbnails")).toHaveCount(0);
      await expect(lightbox.locator(".photo-previous, .photo-next")).toHaveCount(0);
      const videoEl = lightbox.locator("video.moments-lightbox-video");
      await expectVideoStarted(videoEl, expect);
      await assertLightboxCentered(lightbox, videoEl, expect);
    },
  },
  {
    name: "moments-viewer-landscape-video",
    route: "moments",
    coveredBy: "moments-viewer-portrait-video",
    description:
      "Phone-width full-screen viewer playing a single landscape Moments video: centered, clear of the header, with Download and Full screen and no filmstrip or arrows.",
    viewports: ["narrow"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`[data-moment-id="${world.videoPost}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const videoPost = page.locator(`[data-moment-id="${world.videoPost}"]`);
      await videoPost.scrollIntoViewIfNeeded();
      await videoPost.getByRole("button", { name: "Open video in lightbox" }).click();
      const lightbox = page.getByRole("dialog");
      await expect(lightbox).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Download" })).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Full screen" })).toBeVisible();
      await expect(lightbox.locator(".photo-thumbnails")).toHaveCount(0);
      await expect(lightbox.locator(".photo-previous, .photo-next")).toHaveCount(0);
      const videoEl = lightbox.locator("video.moments-lightbox-video");
      await expectVideoStarted(videoEl, expect);
      await assertLightboxCentered(lightbox, videoEl, expect);
    },
  },
  {
    name: "moments-viewer-photo",
    route: "moments",
    description:
      "Phone-width full-screen viewer showing a single Moments photo: centered, clear of the header, with zoom and Download controls and no filmstrip or arrows.",
    viewports: ["narrow"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`[data-moment-id="${world.heroPost}"] .moments-photos-single img`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const heroPost = page.locator(`[data-moment-id="${world.heroPost}"]`);
      await heroPost.locator(".moments-photo-tile").click();
      const lightbox = page.getByRole("dialog");
      await expect(lightbox).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Download" })).toBeVisible();
      await expect(lightbox.locator(".photo-thumbnails")).toHaveCount(0);
      await expect(lightbox.locator(".photo-previous, .photo-next")).toHaveCount(0);
      const img = lightbox.locator(".photo-viewer-body img.media-preview");
      await expect(img).toBeVisible();
      await expect(img).toHaveJSProperty("complete", true);
      await assertLightboxCentered(lightbox, img, expect);
    },
  },
  {
    name: "moments-viewer-carousel",
    route: "moments",
    description:
      "Multi-photo Moments carousel lightbox at desktop and phone widths with centered image, prev/next arrows, filmstrip thumbnails, navigation, and zoom reset.",
    viewports: ["desktop", "narrow"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`[data-moment-id="${world.collagePost}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const collagePost = page.locator(`[data-moment-id="${world.collagePost}"]`);
      await collagePost.scrollIntoViewIfNeeded();
      await collagePost.locator(".moments-photo-tile").first().click();

      const lightbox = page.getByRole("dialog");
      await expect(lightbox).toBeVisible();
      await expect(lightbox.locator(".photo-viewer-body.has-arrows")).toHaveCount(1);
      await expect(lightbox.locator(".photo-previous")).toBeVisible();
      await expect(lightbox.locator(".photo-next")).toBeVisible();
      await expect(lightbox.locator(".photo-thumbnail")).toHaveCount(5);

      const waitLoadedStageImage = async () => {
        const img = lightbox.locator(".photo-viewer-body img.media-preview");
        await expect(img).toBeVisible();
        await expect.poll(() => img.evaluate((el) => el.complete && el.naturalWidth > 0)).toBe(true);
        return img;
      };

      await expect(lightbox.locator(".photo-viewer-info")).toContainText("1 / 5");
      await assertLightboxCentered(lightbox, await waitLoadedStageImage(), expect);

      // Navigate via arrow and via filmstrip to verify ResetPhotoZoom keeps each item centered.
      await lightbox.getByRole("button", { name: "Next item" }).click();
      await expect(lightbox.locator(".photo-viewer-info")).toContainText("2 / 5");
      await assertLightboxCentered(lightbox, await waitLoadedStageImage(), expect);

      await lightbox.locator(".photo-thumbnail").nth(2).click();
      await expect(lightbox.locator(".photo-viewer-info")).toContainText("3 / 5");
      await assertLightboxCentered(lightbox, await waitLoadedStageImage(), expect);

      // Zoom in and reset zoom (playwright.config.mjs already sets reducedMotion: "reduce",
      // so react-zoom-pan-pinch completes synchronously under the fixed clock).
      await lightbox.getByRole("button", { name: "Zoom in" }).click();
      await expect(lightbox.locator(".photo-zoom-level")).not.toHaveText("100%");
      await lightbox.getByRole("button", { name: "Reset zoom" }).click();
      await expect(lightbox.locator(".photo-zoom-level")).toHaveText("100%");
      await assertLightboxCentered(lightbox, await waitLoadedStageImage(), expect);
      await page.evaluate(() => {
        if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
      });
    },
  },
  {
    name: "moments-infinite-scroll",
    route: "moments",
    coveredBy: "moments-feed",
    description:
      "Infinite scroll replaces manual load-more: sentinel auto-loads page 2 with loading row, shows inline retry on failure, appends cleanly keeping scroll stable, and stops when next is null.",
    viewports: ["desktop"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      let page2Attempts = 0;
      let releaseFirstAttempt = null;
      const firstAttemptStarted = new Promise((resolve) => {
        page._infiniteScrollFirstStarted = resolve;
      });
      page._infiniteScrollFirstAttemptStarted = firstAttemptStarted;
      page._releaseInfiniteScrollFirstAttempt = () => releaseFirstAttempt?.();
      page._getPage2Attempts = () => page2Attempts;

      await page.route("**/v1/accounts/*/moments*", async (route) => {
        const url = new URL(route.request().url());
        if (!url.pathname.endsWith("/moments") || url.searchParams.has("author")) {
          await route.continue();
          return;
        }
        const before = url.searchParams.get("before");
        if (!before) {
          const response = await route.fetch();
          const json = await response.json();
          await route.fulfill({
            response,
            contentType: "application/json",
            body: JSON.stringify({ ...json, next: "sim-page-2-cursor" }),
          });
          return;
        }
        page2Attempts += 1;
        if (page2Attempts === 1) {
          page._infiniteScrollFirstStarted?.();
          await new Promise((resolve) => {
            releaseFirstAttempt = resolve;
          });
          await route.fulfill({
            status: 503,
            contentType: "application/json",
            body: JSON.stringify({ error: { code: "service_unavailable", message: "Feed temporarily unavailable" } }),
          });
          return;
        }
        await route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            items: [
              {
                id: "sim-older-page-2-post",
                accountId: ACCOUNT.id,
                author: "sim_mei",
                authorName: "Mei Chen",
                createdAt: "1699900000",
                kind: "text",
                text: "Older ridge hike loaded automatically via infinite scroll.",
                media: [],
                likes: [],
                comments: [],
                likedBySelf: false,
                deleted: false,
                location: null,
                share: null,
              },
            ],
            next: null,
            notice: null,
          }),
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
      await expect(page.getByRole("button", { name: "Load older posts" })).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const scroller = page.locator(".moments-scroll");
      await scroller.evaluate((el) => {
        el.scrollTop = el.scrollHeight;
      });
      await page._infiniteScrollFirstAttemptStarted;
      await expect(page.locator(".infinite-scroll-row.is-loading")).toBeVisible();
      expect(page._getPage2Attempts()).toBe(1);

      page._releaseInfiniteScrollFirstAttempt();
      const errorRow = page.locator(".infinite-scroll-row.is-error");
      await expect(errorRow).toBeVisible();
      await expect(errorRow.getByRole("button", { name: "Retry" })).toBeVisible();
      expect(page._getPage2Attempts()).toBe(1);

      const scrollBeforeAppend = await scroller.evaluate((el) => el.scrollTop);
      await errorRow.getByRole("button", { name: "Retry" }).click();
      await expect(page.getByText("Older ridge hike loaded automatically via infinite scroll.")).toBeVisible();
      await expect(page.locator(".infinite-scroll-sentinel")).toHaveCount(0);
      expect(page._getPage2Attempts()).toBe(2);
      const scrollAfterAppend = await scroller.evaluate((el) => el.scrollTop);
      expect(Math.abs(scrollAfterAppend - scrollBeforeAppend)).toBeLessThanOrEqual(4);
    },
  },
  {
    name: "moments-video-touch-tap",
    route: "moments",
    description:
      "Phone-width touch scene tapping a Moments Channels card to open the viewer and tapping an inline Moments video poster anywhere to start playback.",
    viewports: ["compact"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      const videoPost = page.locator(`[data-moment-id="${world.videoPost}"]`);
      await expect(videoPost).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      // 1. Tapping a Channels video card on touch opens the shared full-screen lightbox and resolves video playback.
      const channelsPost = page.locator(`[data-moment-id="${world.channelsVideoPost}"]`);
      await channelsPost.scrollIntoViewIfNeeded();
      const channelsCard = channelsPost.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" });
      await expect(channelsCard).toBeVisible();
      await channelsCard.tap();
      const lightbox = page.getByRole("dialog");
      await expect(lightbox).toBeVisible();
      const channelsVideo = lightbox.locator("video.moments-lightbox-video");
      await expectVideoStarted(channelsVideo, expect);
      await page.keyboard.press("Escape");
      await expect(lightbox).toBeHidden();

      // 2. Tapping an inline Moments video poster (even off-center, outside the play badge) starts playback inline.
      const videoPost = page.locator(`[data-moment-id="${world.videoPost}"]`);
      await videoPost.scrollIntoViewIfNeeded();
      const posterImg = videoPost.locator(".moments-video-poster img.moments-media-img");
      await expect(posterImg).toBeVisible();
      await expect(posterImg).toHaveJSProperty("complete", true);
      const posterHit = videoPost.locator("button.moments-video-poster-hit");
      await expect(posterHit).toBeVisible();

      const hitResult = await posterHit.evaluate((button) => {
        const rect = button.getBoundingClientRect();
        const centerHit = document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2);
        const cornerHit = document.elementFromPoint(rect.left + rect.width * 0.22, rect.top + rect.height * 0.3);
        return {
          centerInButton: Boolean(centerHit && button.contains(centerHit)),
          cornerInButton: Boolean(cornerHit && button.contains(cornerHit)),
        };
      });
      expect(hitResult).toEqual({ centerInButton: true, cornerInButton: true });

      await posterHit.tap();
      const videoEl = videoPost.locator("video.moments-video-el");
      await expectVideoStarted(videoEl, expect);
      await expect(videoPost.getByRole("button", { name: "Download" })).toBeVisible();
      await expect(videoPost.getByRole("button", { name: "Open video in lightbox" })).toBeVisible();
    },
  },
  {
    name: "moments-pull-to-refresh",
    route: "moments",
    preservePointer: true,
    description:
      "Phone-width touch pull-to-refresh gesture refreshes page 1 via refresh=true, merges new posts without losing existing items, and displays the pull indicator.",
    viewports: ["compact"],
    setup: momentsWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      let refreshCount = 0;
      let releaseRefresh = null;
      const refreshStarted = new Promise((resolve) => {
        page._ptrRefreshStarted = resolve;
      });
      page._ptrWaitRefreshStarted = refreshStarted;
      page._ptrReleaseRefresh = () => releaseRefresh?.();
      page._ptrGetRefreshCount = () => refreshCount;

      await page.route("**/v1/accounts/*/moments*", async (route) => {
        const url = new URL(route.request().url());
        if (!url.pathname.endsWith("/moments") || url.searchParams.has("author") || url.searchParams.get("refresh") !== "true") {
          await route.continue();
          return;
        }
        refreshCount += 1;
        const response = await route.fetch();
        const json = await response.json();
        page._ptrRefreshStarted?.();
        await new Promise((resolve) => {
          releaseRefresh = resolve;
        });
        const freshPost = {
          id: "sim-ptr-fresh-post",
          accountId: ACCOUNT.id,
          author: "sim_mei",
          authorName: "Mei Chen",
          createdAt: "1700000900",
          kind: "text",
          text: "Fresh sunrise coffee from pull-to-refresh.",
          media: [],
          likes: [],
          comments: [],
          likedBySelf: false,
          deleted: false,
          location: null,
          share: null,
        };
        await route.fulfill({
          response,
          contentType: "application/json",
          body: JSON.stringify({
            ...json,
            items: [freshPost, ...(json.items ?? [])],
          }),
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const scroller = page.locator(".moments-scroll");
      expect(await scroller.evaluate((el) => getComputedStyle(el).overscrollBehaviorY)).toBe("contain");

      // Dispatch a touch pull-down gesture from scrollTop === 0 past the threshold, then release.
      await scroller.evaluate((el) => {
        el.scrollTop = 0;
        const rect = el.getBoundingClientRect();
        const x = rect.left + rect.width / 2;
        const startY = rect.top + 80;
        const makeTouch = (y) => new Touch({ identifier: 1, target: el, clientX: x, clientY: y, pageX: x, pageY: y });
        el.dispatchEvent(new TouchEvent("touchstart", { touches: [makeTouch(startY)], changedTouches: [makeTouch(startY)], cancelable: true, bubbles: true }));
        for (const dy of [30, 80, 140, 190]) {
          const t = makeTouch(startY + dy);
          el.dispatchEvent(new TouchEvent("touchmove", { touches: [t], changedTouches: [t], cancelable: true, bubbles: true }));
        }
        el.dispatchEvent(new TouchEvent("touchend", { touches: [], changedTouches: [makeTouch(startY + 190)], cancelable: true, bubbles: true }));
      });

      await page._ptrWaitRefreshStarted;
      await expect(page.locator(".pull-to-refresh-slot.is-refreshing")).toBeVisible();
      expect(page._ptrGetRefreshCount()).toBe(1);

      page._ptrReleaseRefresh();
      await expect(page.getByText("Fresh sunrise coffee from pull-to-refresh.")).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
      await expect(page.locator(".pull-to-refresh-slot.is-refreshing")).toHaveCount(0);

      // Hold a pull-ready gesture with no open request so the visual snapshot captures the pull indicator cleanly.
      await scroller.evaluate((el) => {
        el.scrollTop = 0;
        const rect = el.getBoundingClientRect();
        const x = rect.left + rect.width / 2;
        const startY = rect.top + 80;
        const makeTouch = (y) => new Touch({ identifier: 2, target: el, clientX: x, clientY: y, pageX: x, pageY: y });
        el.dispatchEvent(new TouchEvent("touchstart", { touches: [makeTouch(startY)], changedTouches: [makeTouch(startY)], cancelable: true, bubbles: true }));
        for (const dy of [36, 96, 160]) {
          const t = makeTouch(startY + dy);
          el.dispatchEvent(new TouchEvent("touchmove", { touches: [t], changedTouches: [t], cancelable: true, bubbles: true }));
        }
      });
      await expect(page.locator(".pull-to-refresh-slot.is-ready")).toBeVisible();
    },
  },
  {
    name: "moments-video-fullscreen-menu",
    route: "moments",
    description:
      "Phone-width touch scene verifying app overflow menu outside-tap dismissal and fullscreen video native overflow menu dismissal (tap outside + layered Escape/Back).",
    viewports: ["compact"],
    setup: momentsChannelsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`[data-moment-id="${world.channelsVideoPost}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const videoPost = page.locator(`[data-moment-id="${world.channelsVideoPost}"]`);
      await videoPost.scrollIntoViewIfNeeded();

      // 1. App overflow menu on touch: tap to open, tap outside on touch to dismiss.
      await videoPost.locator("button.moments-more-btn").tap();
      const postMenu = videoPost.locator(".moments-card-menu");
      await expect(postMenu).toBeVisible();
      const authorBox = await videoPost.locator(".moments-author-meta").boundingBox();
      expect(authorBox).not.toBeNull();
      await page.touchscreen.tap(authorBox.x + 8, authorBox.y + 8);
      await expect(postMenu).toBeHidden();

      // 2. Open video lightbox: must render untransformed .photo-video-stage (no TransformWrapper).
      await videoPost.getByRole("button", { name: "Play Channels video: Fog rolling across the Marin headlands" }).tap();
      const lightbox = page.getByRole("dialog");
      await expect(lightbox).toBeVisible();
      await expect(lightbox.locator(".photo-video-stage")).toHaveCount(1);
      await expect(lightbox.locator(".photo-transform")).toHaveCount(0);
      const videoEl = lightbox.locator("video.moments-lightbox-video");
      await expectVideoStarted(videoEl, expect);

      // 3. Enter native video fullscreen via our Full screen button (targets <video> directly).
      await lightbox.getByRole("button", { name: "Full screen" }).tap();
      await expect.poll(() => page.evaluate(() => document.fullscreenElement?.tagName ?? null)).toBe("VIDEO");

      // 4. Open native video overflow menu (⋮), dismiss via outside touch tap, then verify layered Escape.
      const cdp = await page.context().newCDPSession(page);
      try {
        const inspectOverflow = async () => {
          const doc = await cdp.send("DOM.getDocument", { depth: -1, pierce: true });
          const findNode = (node, pred) => {
            if (!node) return null;
            if (pred(node)) return node;
            for (const list of [node.children, node.shadowRoots]) {
              if (!list) continue;
              for (const child of list) {
                const hit = findNode(child, pred);
                if (hit) return hit;
              }
            }
            return null;
          };
          const vid = findNode(doc.root, (node) => node.nodeName === "VIDEO");
          if (!vid) return { btnBox: null, closed: true };
          const btn = findNode(vid, (node) => (node.attributes ?? []).some((a) => String(a).includes("overflow-button")));
          const list = findNode(vid, (node) => (node.attributes ?? []).some((a) => String(a).includes("overflow-menu-list")));
          let btnBox = null;
          if (btn) {
            try {
              const box = await cdp.send("DOM.getBoxModel", { nodeId: btn.nodeId });
              const q = box.model.border;
              btnBox = { x: (q[0] + q[4]) / 2, y: (q[1] + q[5]) / 2 };
            } catch {
              btnBox = null;
            }
          }
          const attrs = list?.attributes ?? [];
          const ci = attrs.indexOf("class");
          const cls = ci >= 0 ? String(attrs[ci + 1] ?? "") : "";
          return { btnBox, closed: cls.split(/\s+/).includes("closed") };
        };

        await expect.poll(async () => Boolean((await inspectOverflow()).btnBox)).toBe(true);
        const before = await inspectOverflow();
        await page.touchscreen.tap(before.btnBox.x, before.btnBox.y);
        await expect.poll(async () => (await inspectOverflow()).closed).toBe(false);

        // Tap outside the menu on the video surface: menu dismisses while staying in fullscreen.
        await page.touchscreen.tap(48, 120);
        await expect.poll(async () => (await inspectOverflow()).closed).toBe(true);
        expect(await page.evaluate(() => document.fullscreenElement?.tagName ?? null)).toBe("VIDEO");

        // Re-open menu, then Escape #1 closes ONLY the menu; Escape #2 exits fullscreen ONLY (lightbox stays open).
        await page.touchscreen.tap(before.btnBox.x, before.btnBox.y);
        await expect.poll(async () => (await inspectOverflow()).closed).toBe(false);
        await page.keyboard.press("Escape");
        await expect.poll(async () => (await inspectOverflow()).closed).toBe(true);
        expect(await page.evaluate(() => document.fullscreenElement?.tagName ?? null)).toBe("VIDEO");

        await page.keyboard.press("Escape");
        await expect.poll(() => page.evaluate(() => document.fullscreenElement?.tagName ?? null)).toBeNull();
        await expect(lightbox).toBeVisible();
      } finally {
        await cdp.detach().catch(() => {});
      }
      await assertLightboxCentered(lightbox, videoEl, expect);
    },
  },
  {
    name: "moments-feed-wakeup",
    route: "moments",
    description: "The Moments feed after a live moment_feed.updated wakeup: left-rail dot, Feed tab dot, and the in-feed New posts pill.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      const world = await momentsWorld(sim);
      await sim.client.markMomentNoticesRead(ACCOUNT.id);
      await sim.client.markMomentsRead(ACCOUNT.id);
      return {
        ...world,
        publishFriendPost: async () => {
          await sim.advance(60);
          const id = await sim.momentPost({
            author: "sim_mei",
            text: "Evening breeze along the bay — catching the last ferry home.",
            notify: true,
          });
          await sim.momentFeedSettled(id);
          return id;
        },
      };
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await world.publishFriendPost();
      const wakeup = page.getByRole("button", { name: "New posts available, refresh feed" });
      await expect(wakeup).toBeVisible();
      await expect(wakeup).toContainText("New posts");
      await expect(wakeup).toContainText("Latest from Mei Chen");
      await expect(page.locator(".moments-tab-dot")).toBeVisible();
      await expect(page.getByRole("button", { name: "Moments, new posts" })).toBeVisible();
    },
  },
  {
    name: "moments-feed-clear-on-open",
    route: "chats",
    coveredBy: "moments-feed",
    description:
      "Clicking Moment from the sidebar clears the feed indicator when page 1 loads (even if the notified post is absent), staying on Moments keeps a newly arrived indicator until refreshed, and clicking Moment on the sidebar while on Moments refreshes and clears it.",
    viewports: ["desktop"],
    setup: async (sim) => {
      const world = await momentsWorld(sim);
      await sim.client.markMomentNoticesRead(ACCOUNT.id);
      await sim.client.markMomentsRead(ACCOUNT.id);
      await sim.advance(60);
      const initialUnreadId = await sim.momentPost({
        author: "sim_mei",
        text: "Brief note removed before opening Moments.",
        notify: true,
      });
      await sim.momentFeedSettled(initialUnreadId);
      return {
        ...world,
        initialUnreadId,
        feedStatus: () => sim.client.momentsStatus(ACCOUNT.id),
        publishFriendPost: async (author = "sim_daniel", text = "Evening breeze along the bay — catching the last ferry home.") => {
          await sim.advance(60);
          const id = await sim.momentPost({
            author,
            text,
            notify: true,
          });
          await sim.momentFeedSettled(id);
          return id;
        },
      };
    },
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page, world }) => {
      await page.route("**/v1/accounts/*/moments*", async (route) => {
        const url = new URL(route.request().url());
        if (route.request().method() !== "GET" || !url.pathname.endsWith("/moments") || url.searchParams.has("author") || url.searchParams.has("before")) {
          await route.continue();
          return;
        }
        const response = await route.fetch();
        const json = await response.json();
        await route.fulfill({
          response,
          contentType: "application/json",
          body: JSON.stringify({
            ...json,
            items: (json.items ?? []).filter((post) => post.id !== world.initialUnreadId),
          }),
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Moments, new posts" })).toBeVisible();
      await expect(page.locator(".moments-rail-dot")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      // 1. Clicking Moment from Chats loads fresh page 1 and clears the indicator even when the notified post is absent.
      await page.getByRole("button", { name: "Moments, new posts" }).click();
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
      await expect(page.getByText("Brief note removed before opening Moments.")).toHaveCount(0);
      await expect(page.locator(".moments-rail-dot")).toHaveCount(0);
      await expect(page.locator(".moments-tab-dot")).toHaveCount(0);
      await expect(page.getByRole("button", { name: "New posts available, refresh feed" })).toHaveCount(0);
      await expect.poll(async () => (await world.feedStatus()).feed?.hasUnread).toBe(false);

      // 2. Staying on Moments without refreshing keeps the red dot and wakeup pill for a newly arriving post.
      await world.publishFriendPost();
      const wakeup = page.getByRole("button", { name: "New posts available, refresh feed" });
      await expect(wakeup).toBeVisible();
      await expect(page.locator(".moments-rail-dot")).toBeVisible();
      await expect(page.locator(".moments-tab-dot")).toBeVisible();

      // 3. Clicking Moment on the sidebar while already on Moments refreshes the feed and clears the indicator.
      await page.getByRole("button", { name: "Moments, new posts" }).click();
      await expect(page.getByText("Evening breeze along the bay — catching the last ferry home.")).toBeVisible();
      await expect(page.locator(".moments-rail-dot")).toHaveCount(0);
      await expect(page.locator(".moments-tab-dot")).toHaveCount(0);
      await expect(wakeup).toHaveCount(0);
      await expect.poll(async () => (await world.feedStatus()).feed?.hasUnread).toBe(false);

      // 4. Clicking the Feed tab while already on Moments also refreshes and clears a newly arrived indicator.
      await world.publishFriendPost("sim_mei", "Late-night tea on the porch before calling it a day.");
      await expect(wakeup).toBeVisible();
      await expect(page.locator(".moments-tab-dot")).toBeVisible();
      await page.getByRole("button", { name: "Feed, new posts" }).click();
      await expect(page.getByText("Late-night tea on the porch before calling it a day.")).toBeVisible();
      await expect(page.locator(".moments-rail-dot")).toHaveCount(0);
      await expect(page.locator(".moments-tab-dot")).toHaveCount(0);
      await expect(wakeup).toHaveCount(0);
      await expect.poll(async () => (await world.feedStatus()).feed?.hasUnread).toBe(false);
    },
  },
  {
    name: "moments-own-album-pinned",
    route: "moment-album",
    description: "Own Moments album in Feed view with a pinned older post floated to the top, Pinned pill, and overflow menu showing Unpin from album.",
    viewports: ["desktop", "narrow"],
    setup: momentsPinnedWorld,
    target: (world) => ({ account: ACCOUNT.id, username: world.ownUsername }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("3 posts · 1 pinned")).toBeVisible();
      await expect(page.locator(".moments-pinned-group")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await page.locator(".own-hero-segmented-btn", { hasText: "Feed" }).click();
      const firstCard = page.locator(".moments-card").first();
      await expect(firstCard).toHaveAttribute("data-moment-id", world.pinnedPost);
      await expect(firstCard.locator(".moments-pinned-pill")).toHaveText("Pinned");
      await firstCard.getByRole("button", { name: "Post actions", exact: true }).click();
      const menu = page.getByRole("menu");
      await expect(menu.getByRole("menuitem", { name: "Unpin from album", exact: true })).toBeVisible();
    },
  },
  {
    name: "moments-own-album-pinned-grid",
    route: "moment-album",
    description: "Own Moments album in Grid view showing the dedicated Pinned section at top with a corner Pinned badge.",
    viewports: ["desktop", "narrow"],
    setup: momentsPinnedWorld,
    target: (world) => ({ account: ACCOUNT.id, username: world.ownUsername }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("3 posts · 1 pinned")).toBeVisible();
      await expect(page.locator(".moments-pinned-group .moments-grid-pin-badge")).toHaveText("Pinned");
    },
  },
  {
    name: "moments-album-pin-toggle",
    route: "moment-album",
    coveredBy: "moments-own-album-pinned",
    description: "Unpinning a post returns it to chronological order and pinning another floats it to the top through the simulator.",
    viewports: ["desktop"],
    setup: momentsPinnedWorld,
    target: (world) => ({ account: ACCOUNT.id, username: world.ownUsername }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("3 posts · 1 pinned")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await page.locator(".own-hero-segmented-btn", { hasText: "Feed" }).click();
      const cards = page.locator(".moments-card");
      await expect(cards.first()).toHaveAttribute("data-moment-id", world.pinnedPost);

      // Unpin oldest post -> newest post returns to the top.
      await cards.first().getByRole("button", { name: "Post actions", exact: true }).click();
      await page.getByRole("menuitem", { name: "Unpin from album", exact: true }).click();
      await expect(page.getByText("3 posts", { exact: true })).toBeVisible();
      await expect(cards.first()).toHaveAttribute("data-moment-id", world.thirdOwn);

      // Pin the middle post -> floats to top with Pinned pill.
      const middleCard = page.locator(`[data-moment-id="${world.secondOwn}"]`);
      await middleCard.getByRole("button", { name: "Post actions", exact: true }).click();
      await page.getByRole("menuitem", { name: "Pin to album", exact: true }).click();
      await expect(cards.first()).toHaveAttribute("data-moment-id", world.secondOwn);
      await expect(cards.first().locator(".moments-pinned-pill")).toHaveText("Pinned");
    },
  },
];
