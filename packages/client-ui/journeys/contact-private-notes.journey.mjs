import { readFile } from "node:fs/promises";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";
import { row } from "../scenes/shared.mjs";

export default {
  description: "Open a contact card, add a private description and remark image, inspect the image full size, and remove it.",
  viewport: "desktop",
  setup: standardWorld,
  route: "contacts",
  target: () => ({ account: ACCOUNT.id }),
  ready: async ({ page, expect }) => {
    await expect(row(page, "Mei Chen")).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Private notes on a contact card", "Open Mei Chen's contact card from Contacts");
    const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
    await details.focus();
    await details.press("Enter");
    const dialog = page.getByRole("dialog", { name: "Contact details" });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByText("Private notes", { exact: true })).toBeVisible();
    await video.pause(700);

    await video.caption("Expand the private description field and save automatically");
    await dialog.getByRole("button", { name: "Add description", exact: true }).click();
    const desc = dialog.getByRole("textbox", { name: "Private description" });
    await expect(desc).toBeVisible();
    await video.type(desc, "Met at Shanghai Design Week 2025. Prefers afternoon calls.");
    await desc.blur();
    await expect(dialog.locator(".contact-remark .contact-save-status")).toHaveText("Saved", { timeout: 30_000 });
    await video.pause(800);

    await video.caption("Attach a private remark image and view it full size");
    const photo = await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url));
    await dialog.locator('input[type="file"]').setInputFiles({
      name: "business-card.jpg",
      mimeType: "image/jpeg",
      buffer: photo,
    });
    const thumb = dialog.getByRole("button", { name: "View remark image", exact: true });
    await expect(thumb).toBeVisible({ timeout: 30_000 });
    await video.pause(700);

    await thumb.click();
    const viewer = page.getByRole("dialog", { name: /Remark image/ });
    await expect(viewer).toBeVisible();
    await video.pause(1000);
    await viewer.getByRole("button", { name: "Close", exact: true }).click();
    await expect(viewer).toHaveCount(0);

    await video.caption("Remove the remark image to return to the compact Add image chip");
    await dialog.getByRole("button", { name: "Remove", exact: true }).click();
    await expect(dialog.getByRole("button", { name: "Add image", exact: true })).toBeVisible({ timeout: 30_000 });
    await video.caption(null);
    await video.pause(900);
  },
};
