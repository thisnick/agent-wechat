import { ACCOUNT } from "../scenes/accounts.mjs";
import { momentsWorld } from "../scenes/moments-scenes.mjs";

export default {
  description: "Reply to a Moments comment and move keyboard focus between the rounded reply bar and Send.",
  viewport: "desktop",
  setup: momentsWorld,
  route: "moment-detail",
  target: (world) => ({ account: ACCOUNT.id, postId: world.heroPost }),
  prepare: async ({ page }) => page.emulateMedia({ colorScheme: "dark" }),
  ready: async ({ page, expect }) => {
    await expect(page.getByPlaceholder(/Add a comment/)).toBeVisible();
    await page.locator(".moments-reply-bar").scrollIntoViewIfNeeded();
  },
  run: async ({ page, expect, video }) => {
    await video.caption("Choose Reply to focus the rounded comment field");
    await page.getByRole("button", { name: "Reply", exact: true }).first().click();
    const reply = page.getByPlaceholder(/Reply to/);
    await expect(reply).toBeFocused();
    await video.type(reply, "What a view! Thanks for the tip.");
    await video.pause(1200);
    await video.caption("Tab moves the focus ring to Send");
    await reply.press("Tab");
    const send = page.getByRole("button", { name: "Send", exact: true });
    await expect(send).toBeFocused();
    await video.pause(1400);
    await video.caption("Shift+Tab returns to the reply");
    await send.press("Shift+Tab");
    await expect(reply).toBeFocused();
    await video.pause(1400);
    await video.caption(null);
  },
};
