import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Enable join approval and appoint a group administrator in Conversation details.",
  viewport: "desktop",
  setup: standardWorld,
  route: "info",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  ready: async ({ page, expect }) => {
    const panel = page.getByRole("complementary", { name: "Conversation details" });
    await expect(panel).toBeVisible();
    await expect(panel.getByRole("switch", { name: "Join approval" })).toHaveAttribute("aria-checked", "false");
  },
  run: async ({ page, expect, video }) => {
    const panel = page.getByRole("complementary", { name: "Conversation details" });

    await video.chapter("Join approval", "Require owner or administrator approval for new members");
    const approvalSwitch = panel.getByRole("switch", { name: "Join approval" });
    await approvalSwitch.click();
    await expect(approvalSwitch).toHaveAttribute("aria-checked", "true");
    await video.pause(900);

    await video.chapter("Administrators", "Appoint Mei Chen as a group administrator");
    await panel.getByRole("button", { name: /Administrators/ }).click();
    const dialog = page.getByRole("dialog", { name: /Administrators/ });
    await expect(dialog).toBeVisible();
    await video.pause(600);
    await dialog.getByRole("switch", { name: "Make Mei Chen an administrator" }).click();
    await expect(dialog.getByRole("switch", { name: "Remove Mei Chen as administrator" })).toHaveAttribute("aria-checked", "true");
    await video.pause(700);
    await dialog.getByRole("button", { name: "Done" }).click();
    await expect(dialog).toBeHidden();
    const adminBadge = panel.locator(".member-role-badge.is-admin");
    await expect(adminBadge).toHaveText("Admin");
    await adminBadge.scrollIntoViewIfNeeded();
    await video.pause(1200);
  },
};
