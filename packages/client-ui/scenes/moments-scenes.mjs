import { ACCOUNT } from "./accounts.mjs";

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

  // Compact link & Channels live cards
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
  await sim.client.moments(ACCOUNT.id, { refresh: true });
  await sim.client.moments(ACCOUNT.id, { author: "sim_mei", refresh: true });

  return {
    mei: "sim_mei",
    daniel: "sim_daniel",
    heroPost,
    collagePost,
    videoPost,
    ownPost,
  };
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
  await sim.client.moments(ACCOUNT.id, { refresh: true });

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
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Moments" })).toBeVisible();
      await expect(page.getByText("Golden hour over the ridge before the fog rolled back in.", { exact: false })).toBeVisible();
      await expect(page.getByText("Morning light through the redwoods after yesterday's rain.", { exact: false })).toBeVisible();
      await expect(page.getByRole("button", { name: "View all 3 comments" })).toBeVisible();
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
];
