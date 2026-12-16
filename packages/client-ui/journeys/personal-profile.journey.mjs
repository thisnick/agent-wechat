// End-to-end walkthrough of the unified Me Hub and upgraded My Moments self album:
// edit profile fields, crop & upload own avatar and Moments cover, inspect & reset QR code,
// and verify the live cover and avatar on both Me Hub and My Moments.
import { readFile } from "node:fs/promises";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { momentsWorld } from "../scenes/moments-scenes.mjs";

async function loadFixture(name) {
  return {
    name,
    mimeType: "image/jpeg",
    buffer: await readFile(new URL(`../../../docs/demo/gallery/fixtures/media/${name}`, import.meta.url)),
  };
}

export default {
  description:
    "Open Me Hub from the rail avatar, edit profile fields, crop and upload a new avatar and Moments cover, reset personal QR code, and view My Moments.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await momentsWorld(sim);
    const profile = await sim.client.ownProfile(ACCOUNT.id, { refresh: true });
    return { ...world, ownUsername: profile.username };
  },
  route: "chats",
  target: () => ({ account: ACCOUNT.id }),
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("button", { name: "Me — Personal Profile" })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    const photo = await loadFixture("afternoon-walk.jpg");

    await video.chapter("Open Me Hub", "Click your avatar at the top of the rail to open your Personal Profile");
    await video.caption("Personal profile, Moments cover, QR code and own Moments live together under Me");
    await page.getByRole("button", { name: "Me — Personal Profile" }).click();
    await expect(page.getByRole("heading", { name: "Me", exact: true })).toBeVisible();
    await expect(page.getByText("Building calm tools for daily chats").first()).toBeVisible();
    await video.pause(1400);

    await video.chapter("Edit profile details", "Update Name and What's Up inline");
    await video.caption("Profile edits sync directly to WeChat and update the hero immediately");
    const nameRow = page.locator(".me-row", { hasText: "Name" }).first();
    await nameRow.getByRole("button", { name: "Edit" }).click();
    const nameInput = page.getByRole("textbox", { name: "Name" });
    await nameInput.fill("");
    await video.type(nameInput, "Alex M.");
    await page.getByRole("button", { name: "Save" }).click();
    await expect(page.locator(".own-hero-name", { hasText: "Alex M." })).toBeVisible();
    await video.pause(1100);

    await video.chapter("Update profile photo", "Crop and upload a new square avatar");
    await video.caption("Choosing a new photo crops to square JPEG, strips metadata and refreshes every avatar");
    await page.getByRole("button", { name: "Change profile photo" }).click();
    const avatarDialog = page.getByRole("dialog", { name: "Update Profile Photo" });
    await expect(avatarDialog).toBeVisible();
    await avatarDialog.locator('input[type="file"]').setInputFiles(photo);
    await expect(avatarDialog.locator("img.profile-crop-img")).toBeVisible();
    await video.pause(900);
    await avatarDialog.getByRole("button", { name: "Save Photo" }).click();
    await expect(avatarDialog).toBeHidden();
    await video.pause(1200);

    await video.chapter("Update Moments cover", "Change the Moments cover right from the shared hero");
    await video.caption("Moments cover uploads update both Me Hub and the My Moments self album");
    await page.getByRole("button", { name: "Change cover" }).click();
    const coverDialog = page.getByRole("dialog", { name: "Update Moments Cover" });
    await expect(coverDialog).toBeVisible();
    await coverDialog.locator('input[type="file"]').setInputFiles(photo);
    await expect(coverDialog.locator("img.profile-crop-img")).toBeVisible();
    await video.pause(900);
    await coverDialog.getByRole("button", { name: "Save Cover" }).click();
    await expect(coverDialog).toBeHidden();
    await video.pause(1200);

    await video.chapter("Personal QR Code", "Switch styles or reset your QR code with confirmation");
    await video.caption("Personal QR codes are fetched live and never cached on disk");
    await page.getByRole("button", { name: "My QR Code" }).click();
    const qrDialog = page.getByRole("dialog", { name: "My QR Code" });
    await expect(qrDialog.locator("img.own-qr-img")).toBeVisible();
    await video.pause(900);
    await qrDialog.getByRole("button", { name: "Reset QR" }).click();
    await expect(qrDialog.getByRole("button", { name: "Reset QR Code" })).toBeVisible();
    await video.pause(800);
    await qrDialog.getByRole("button", { name: "Reset QR Code" }).click();
    await expect(qrDialog.getByRole("button", { name: "Reset QR" })).toBeVisible();
    await video.pause(900);
    await qrDialog.getByRole("button", { name: "Close" }).click();

    await video.chapter("My Moments", "View your Moments grid inside Me or open the upgraded My Moments album");
    await video.caption("Both Me Hub and My Moments share the same live cover and editable avatar hero");
    await page.getByRole("tab", { name: "My Moments" }).click();
    await expect(page.locator(".moments-album-grid")).toBeVisible();
    await video.pause(1600);
    await video.caption(null);
  },
};
