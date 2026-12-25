import { readFile } from "node:fs/promises";
import { ACCOUNT } from "./accounts.mjs";
import { momentsWorld } from "./moments-scenes.mjs";

async function meWorld(sim) {
  const world = await momentsWorld(sim);
  const profile = await sim.client.ownProfile(ACCOUNT.id, { refresh: true });
  return { ...world, ownUsername: profile.username };
}

async function samplePhotoFile() {
  return {
    name: "afternoon-walk.jpg",
    mimeType: "image/jpeg",
    buffer: await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url)),
  };
}

export const meScenes = [
  {
    name: "me-profile",
    route: "me",
    description: "The unified Me Hub showing Moments cover, own avatar, personal profile fields and inline editing.",
    viewports: ["desktop", "narrow"],
    setup: meWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Me", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "Change cover" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Change profile photo" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "Personal Profile" })).toHaveAttribute("aria-selected", "true");
      await expect(page.getByText("Building calm tools for daily chats").first()).toBeVisible();
      await expect(page.getByText("US · California · San Francisco")).toBeVisible();
      await page.waitForFunction(() => {
        const img = document.querySelector("img.own-hero-cover-img");
        return Boolean(img?.complete && img.naturalWidth > 0);
      });
    },
  },
  {
    name: "me-qr-dialog",
    route: "me",
    description: "The personal QR code modal with Classic and Colorful styles, Save PNG, Copy link and Reset QR actions.",
    viewports: ["desktop"],
    setup: meWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "My QR Code" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "My QR Code" }).click();
      const dialog = page.getByRole("dialog", { name: "My QR Code" });
      await expect(dialog).toBeVisible();
      await expect(dialog.locator("img.own-qr-img")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Save PNG" })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Copy link" })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Reset QR" })).toBeVisible();
    },
  },
  {
    name: "me-status-dialog",
    route: "me",
    description: "The 24-hour personal text status dialog showing grouped status icons, text counter, and the explicit audience preview before posting.",
    viewports: ["desktop"],
    setup: meWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Set status" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Set status" }).click();
      const dialog = page.getByRole("dialog", { name: "24-Hour Status" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Post status" })).toBeDisabled();
      await dialog.getByRole("button", { name: "Coffee" }).click();
      await dialog.getByLabel("Status text (optional)").fill("Afternoon pour-over");
      await expect(dialog.getByRole("button", { name: "Post status" })).toBeDisabled();
      await dialog.getByRole("button", { name: /^Visibility:/i }).click();
      await dialog.getByRole("button", { name: "Only me" }).click();
      await expect(dialog.getByRole("status")).toContainText("Visible to: Only me");
      await expect(dialog.getByRole("button", { name: "Post status" })).toBeEnabled();
    },
  },
  {
    name: "me-avatar-dialog",
    route: "me",
    description: "The interactive square avatar crop and upload modal after selecting a new photo.",
    viewports: ["desktop"],
    setup: meWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Change profile photo" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Change profile photo" }).click();
      const dialog = page.getByRole("dialog", { name: "Update Profile Photo" });
      await expect(dialog).toBeVisible();
      await dialog.locator('input[type="file"]').setInputFiles(await samplePhotoFile());
      await expect(dialog.locator("img.profile-crop-img")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Save Photo" })).toBeEnabled();
    },
  },
  {
    name: "me-moments-tab",
    route: "me",
    description: "The My Moments tab inside the unified Me Hub showing the account's own Moments grid below the shared cover hero.",
    viewports: ["desktop"],
    setup: meWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("tab", { name: "My Moments" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: "My Moments" }).click();
      await expect(page.getByRole("tab", { name: "My Moments" })).toHaveAttribute("aria-selected", "true");
      await expect(page.locator(".moments-album-grid")).toBeVisible();
    },
  },
  {
    name: "me-own-album",
    route: "moment-album",
    description: "The account's own Moments album upgraded with the shared live cover and editable own-avatar hero.",
    viewports: ["desktop", "narrow"],
    setup: meWorld,
    target: (world) => ({ account: ACCOUNT.id, username: world.ownUsername }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Change cover" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Change profile photo" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Edit profile" })).toBeVisible();
      await expect(page.locator(".moments-album-grid")).toBeVisible();
      await page.waitForFunction(() => {
        const img = document.querySelector("img.own-hero-cover-img");
        return Boolean(img?.complete && img.naturalWidth > 0);
      });
    },
  },
];
