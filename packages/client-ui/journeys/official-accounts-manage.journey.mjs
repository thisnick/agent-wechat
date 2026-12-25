// Records searching, following, starring, and unfollowing an Official Account in the client UI.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { officialAccountsWorld } from "../scenes/official-accounts-scenes.mjs";

export default {
  name: "official-accounts-manage",
  description: "Searching for an Official Account by exact ID, following it, starring and unstarring it, and unfollowing it.",
  route: "official-accounts",
  setup: officialAccountsWorld,
  target: () => ({ account: ACCOUNT.id }),
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("heading", { name: "Official Accounts", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "Follow Official Account" })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Manage Official Accounts", "Look up an account by exact ID, follow it, star it, and unfollow it");
    await video.caption("Open the Follow Official Account dialog");
    await page.getByRole("button", { name: "Follow Official Account" }).click();
    const dialog = page.getByRole("dialog", { name: "Follow Official Account" });
    await expect(dialog).toBeVisible();
    await video.pause(400);

    await video.caption("Look up Harbour Weather by exact WeChat ID");
    const input = dialog.getByRole("textbox", { name: "Exact WeChat ID or gh_ ID" });
    await input.fill("harbourweather");
    await dialog.getByRole("button", { name: "Look up" }).click();
    await expect(dialog.getByRole("heading", { name: "Harbour Weather" })).toBeVisible();
    await video.pause(700);

    await video.caption("Follow Harbour Weather");
    await dialog.getByRole("button", { name: "Follow", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Harbour Weather" }).first()).toBeVisible({ timeout: 15_000 });
    await video.pause(700);

    await video.caption("Star Harbour Weather");
    await page.getByRole("button", { name: "Star", exact: true }).click();
    await expect(page.getByRole("button", { name: "Unstar", exact: true })).toBeVisible({ timeout: 15_000 });
    await video.pause(700);

    await video.caption("Unfollow Harbour Weather");
    await page.getByRole("button", { name: "Unfollow", exact: true }).click();
    const confirm = page.getByRole("dialog", { name: /Unfollow Harbour Weather/ });
    await expect(confirm).toBeVisible();
    await video.pause(500);
    await confirm.getByRole("button", { name: "Unfollow", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Latest articles", exact: true })).toBeVisible({ timeout: 15_000 });
    await video.pause(600);
  },
};
