import { ACCOUNT } from "../scenes/accounts.mjs";
import { row, standardWorld } from "../scenes/shared.mjs";

export default {
  description: "Adjusting chat font size in Settings yields the dialog for a live peek-through preview and persists across chats and reloads.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  ready: async ({ page, expect }) => {
    await expect(page.getByText("I can take my car, it fits four")).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    const bubbleFontSize = () =>
      page
        .locator(".messages .bubble")
        .first()
        .evaluate((element) => Number.parseFloat(getComputedStyle(element).fontSize));

    await video.chapter("Chat font size", "Open Settings -> General -> Display over an active conversation");
    await expect.poll(bubbleFontSize).toBe(13);
    await page.getByRole("button", { name: "Settings" }).click();

    const dialog = page.getByRole("dialog", { name: "Settings" });
    const slider = dialog.getByRole("slider", { name: "Chat font size" });
    await expect(slider).toBeVisible();
    await video.pause(700);

    await video.caption("Dragging the slider yields Settings so the live chat resizes in place");
    const box = await slider.boundingBox();
    if (!box) throw new Error("Chat font size slider has no bounding box");
    const y = box.y + box.height / 2;
    const xAt = (step) => box.x + 8.5 + (step / 5) * (box.width - 17);

    // Press on the Default thumb (step 1) and drag across Large (3), Largest (5), Small (0), and settle on Large (3).
    await page.mouse.move(xAt(1), y);
    await page.mouse.down();
    await expect(dialog).toHaveClass(/ui-dialog--peeking/);
    await video.pause(450);

    await page.mouse.move(xAt(3), y, { steps: 10 });
    await expect(slider).toHaveAttribute("aria-valuetext", "Large (16px)");
    await expect.poll(bubbleFontSize).toBe(16);
    await video.pause(700);

    await page.mouse.move(xAt(5), y, { steps: 10 });
    await expect(slider).toHaveAttribute("aria-valuetext", "Largest (20px)");
    await expect.poll(bubbleFontSize).toBe(20);
    await video.pause(800);

    await page.mouse.move(xAt(0), y, { steps: 14 });
    await expect(slider).toHaveAttribute("aria-valuetext", "Small (12px)");
    await expect.poll(bubbleFontSize).toBe(12);
    await video.pause(700);

    await page.mouse.move(xAt(3), y, { steps: 12 });
    await expect(slider).toHaveAttribute("aria-valuetext", "Large (16px)");
    await expect.poll(bubbleFontSize).toBe(16);
    await video.pause(600);

    await page.mouse.up();
    await expect(dialog).not.toHaveClass(/ui-dialog--peeking/);
    await expect(dialog.getByRole("button", { name: "Reset" })).toBeVisible();
    await video.pause(700);
    await video.caption(null);

    await dialog.getByRole("button", { name: "Close settings" }).click();
    await expect(dialog).toHaveCount(0);
    await video.caption("Applies to both group and direct conversations");
    await video.pause(800);

    await row(page, "Mei Chen").click();
    await expect(page.getByText("I booked the place near the station")).toBeVisible();
    await expect.poll(bubbleFontSize).toBe(16);
    await video.pause(900);

    await video.caption("Preference persists across reloads");
    await page.reload();
    await expect(page.getByText("I booked the place near the station")).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("data-chat-font-size", "large");
    await expect.poll(bubbleFontSize).toBe(16);
    await video.pause(1100);
    await video.caption(null);
  },
};
