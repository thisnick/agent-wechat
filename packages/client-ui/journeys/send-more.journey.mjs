// Text, files and videos being sent, with each send held at a chosen state.
import { readFile } from "node:fs/promises";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { holdSends, standardWorld } from "../scenes/scenes.mjs";

const pick = async (page, expect, name, mimeType) => {
  const buffer = await readFile(new URL(`../../../docs/demo/gallery/fixtures/media/${name}`, import.meta.url));
  await expect(async () => {
    await page.locator("input.attachment-input").setInputFiles({ name, mimeType, buffer });
    await expect(page.locator(".composer-attachment")).toHaveCount(1, { timeout: 1500 });
  }).toPass();
};

export default {
  description: "A text, a file and a video being sent, a cancelled text and one that can't be confirmed.",
  viewport: "narrow",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect }) => {
    await expect(page.getByText("I booked the place near the station")).toBeVisible();
    await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
  },
  run: async ({ page, expect, video }) => {
    const held = await holdSends(page, [{}, { state: "needs_review" }, { totalBytes: 100 }, { totalBytes: 100 }]);
    const composer = page.getByRole("textbox", { name: "Message" });
    const send = () => page.locator("button.send-btn").click();

    await video.chapter("Text", "Queued, then cancelled");
    await video.type(composer, "See you at seven");
    await send();
    const text = page.locator("[data-send-state=queued]");
    await expect(text).toBeVisible();
    await video.pause(1500);
    await text.getByRole("button", { name: "Cancel" }).click();
    await expect(text).toHaveCount(0);
    await video.pause(800);

    await video.chapter("Not sure it went", "The text asks you to check first");
    await video.type(composer, "Running late");
    await send();
    await expect(page.getByText("Check the conversation before sending again")).toBeVisible();
    await video.pause(2000);

    for (const [title, name, type] of [["File", "launch-notes.txt", "text/plain"], ["Video", "afternoon-walk.mp4", "video/mp4"]]) {
      await video.chapter(title, "With progress and cancel");
      await pick(page, expect, name, type);
      await send();
      await expect(page.locator("[data-media-state=running]").last()).toBeVisible();
      for (const completedBytes of [30, 60, 90]) {
        held.set({ completedBytes, totalBytes: 100 });
        await video.pause(1000);
      }
    }
    await video.pause(800);
  },
};
