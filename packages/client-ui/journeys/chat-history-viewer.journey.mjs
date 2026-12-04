// A forwarded chat history arrives; the account opens it, views an image, opens the
// nested history, goes back and saves a file.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { HISTORY_TITLE, NESTED_TITLE } from "../scenes/chat-history-scenes.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "A forwarded chat history arrives as a card; opening it shows each message, an image full size, a nested history and a file to save.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect }) => {
    await expect(page.getByText("I booked the place near the station")).toBeVisible();
  },
  run: async ({ page, expect, sim, world, video }) => {
    const card = page.getByRole("button", { name: `Open ${HISTORY_TITLE}` });
    const viewer = page.locator("dialog.chat-history-dialog");

    await video.chapter("A chat history arrives", "Mei forwards several messages as one chat history");
    await sim.advance(30);
    await sim.media(world.mei, "chat_history");
    await expect(card).toBeVisible();
    await video.caption("The card shows the history's title and its first lines");
    await video.pause(1800);
    await video.caption(null);

    await video.chapter("Open it", "Every forwarded message, with its sender and time");
    await card.click();
    await expect(viewer.getByText("Here is everything for Saturday")).toBeVisible();
    await expect(viewer.locator("img.media-preview")).toHaveCount(2);
    await video.pause(1500);

    await video.chapter("View an image", "The thumbnail opens the full image");
    await viewer.getByRole("button", { name: "Open image" }).click();
    await expect(viewer.locator('img[data-media-variant="original"]')).toBeVisible();
    await video.pause(1500);
    await viewer.getByRole("button", { name: "Back" }).click();
    await expect(viewer.getByText("trip-itinerary.txt")).toBeVisible();

    await video.chapter("Open the nested history", "A history forwarded inside this one opens on its own, with a way back");
    await viewer.getByRole("button", { name: `Open ${NESTED_TITLE}` }).click();
    await expect(viewer.getByText("Is the lake trail open this weekend?")).toBeVisible();
    await video.pause(1500);
    await viewer.getByRole("button", { name: "Back" }).click();
    await expect(viewer.getByRole("heading", { name: HISTORY_TITLE })).toBeVisible();

    await video.chapter("Save a file", "Fetch the file, then save it");
    const file = viewer.locator(".chat-history-file");
    // Until the hub has the file, the button fetches it; once it has, the button saves it.
    await file.getByRole("button", { name: "Get original" }).click();
    await expect(file.getByRole("button", { name: "Download" })).toBeEnabled();
    const saved = page.waitForEvent("download");
    await file.getByRole("button", { name: "Download" }).click();
    expect((await saved).suggestedFilename()).toBe("trip-itinerary.txt");
    await video.caption("Saved trip-itinerary.txt");
    await video.pause(1800);
  },
};
