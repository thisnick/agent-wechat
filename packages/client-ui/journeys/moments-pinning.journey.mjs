import { ACCOUNT } from "../scenes/accounts.mjs";
import { momentsWorld } from "../scenes/moments-scenes.mjs";

export default {
  description: "View a pinned post in My Album Grid and Feed, unpin it, and pin a different post to the top of your album.",
  viewport: "desktop",
  setup: async (sim) => {
    const base = await momentsWorld(sim);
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
  },
  route: "moment-album",
  target: (world) => ({ account: ACCOUNT.id, username: world.ownUsername }),
  ready: async ({ page, expect }) => {
    await expect(page.getByText("3 posts · 1 pinned")).toBeVisible();
    await expect(page.locator(".moments-pinned-group")).toBeVisible();
  },
  run: async ({ page, expect, video, world }) => {
    await video.chapter("Pin a Moment on My Album", "Grid view shows a dedicated Pinned section above monthly posts");
    await video.caption("Pinned posts appear in their own section in Grid view");
    await video.pause(900);

    await video.caption("Switch to Feed view to manage pins from each post's ··· menu");
    await page.locator(".own-hero-segmented-btn", { hasText: "Feed" }).click();
    const cards = page.locator(".moments-card");
    await expect(cards.first()).toHaveAttribute("data-moment-id", world.pinnedPost);
    await expect(cards.first().locator(".moments-pinned-pill")).toHaveText("Pinned");
    await video.pause(900);

    await video.caption("Open ··· on a pinned post and choose Unpin from album");
    await cards.first().getByRole("button", { name: "Post actions", exact: true }).click();
    const unpinItem = page.getByRole("menuitem", { name: "Unpin from album", exact: true });
    await expect(unpinItem).toBeVisible();
    await video.pause(700);
    await unpinItem.click();
    await expect(cards.first()).toHaveAttribute("data-moment-id", world.thirdOwn);
    await video.pause(900);

    await video.caption("Pin another post to float it to the top of your album");
    const middleCard = page.locator(`[data-moment-id="${world.secondOwn}"]`);
    await middleCard.getByRole("button", { name: "Post actions", exact: true }).click();
    const pinItem = page.getByRole("menuitem", { name: "Pin to album", exact: true });
    await expect(pinItem).toBeVisible();
    await video.pause(600);
    await pinItem.click();
    await expect(cards.first()).toHaveAttribute("data-moment-id", world.secondOwn);
    await expect(cards.first().locator(".moments-pinned-pill")).toHaveText("Pinned");
    await video.caption(null);
    await video.pause(900);
  },
};
