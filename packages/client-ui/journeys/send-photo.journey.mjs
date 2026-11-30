// Sending, cancelling, failing and settling, with the real UI against the simulator.
import { readFile } from "node:fs/promises";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

const media = (name) => new URL(`../../../docs/demo/gallery/fixtures/media/${name}`, import.meta.url);
const pick = async (page, expect, name, mimeType) => {
  const buffer = await readFile(media(name));
  await expect(async () => {
    await page.locator("input.attachment-input").setInputFiles({ name, mimeType, buffer });
    await expect(page.locator(".composer-attachment")).toHaveCount(1, { timeout: 1500 });
  }).toPass();
};

export default {
  description: "A photo is sent, cancelled, fails and is retried; the bubble shows the picture and a ring.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect }) => {
    await expect(page.getByText("I booked the place near the station")).toBeVisible();
    await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
  },
  run: async ({ page, expect, video }) => {
    // The simulator sends at once. Hold each submission here and report a chosen state
    // instead; `release` passes it on, so a cancelled or failed one never reaches the simulator.
    let stage, held;
    const job = () => ({
      id: "held", accountId: ACCOUNT.id, kind: "send", state: "running", phase: "uploading", attempts: 1,
      cancelRequested: false, retryable: false, reason: null, assetId: null, sourceId: null, threadId: null,
      serverMessageId: null, completedBytes: 0, totalBytes: null, result: {},
      createdAt: "1700000900", updatedAt: "1700000900", ...stage,
    });
    const release = async (route) => {
      const response = await page.request.post(held.url(), { headers: await held.allHeaders(), data: held.postData() });
      await route.fulfill({ response });
    };
    await page.route(/\/v1\/accounts\/[^/]+\/sends$/, async (route) => {
      held = route.request();
      if (stage && held.method() === "POST") return route.fulfill({ status: 202, json: job() });
      return route.continue();
    });
    await page.route(/\/jobs\/held(\/cancel|\/retry)?$/, async (route) => {
      if (route.request().url().endsWith("/cancel")) stage = { state: "cancelled", cancelRequested: true };
      if (route.request().url().endsWith("/retry")) stage = null;
      return stage ? route.fulfill({ json: job() }) : release(route);
    });
    const send = async () => page.locator("button.send-btn").click();
    const pending = page.locator(".message.own[data-media-state]");

    await video.chapter("Send a photo", "The picture shows at once, with a ring where the time will be");
    stage = { completedBytes: 0, totalBytes: 100 };
    await pick(page, expect, "afternoon-walk.jpg", "image/jpeg");
    await video.pause(600);
    await send();
    await expect(pending).toHaveCount(1);
    for (const completedBytes of [15, 40, 65, 90]) {
      stage = { completedBytes, totalBytes: 100 };
      await video.pause(1000);
    }
    stage = null;
    await expect(pending).toHaveCount(0);
    await video.pause(1500);

    await video.chapter("Cancel", "The ✕ is always there while sending");
    stage = { state: "running", completedBytes: 30, totalBytes: 100 };
    await pick(page, expect, "afternoon-walk.jpg", "image/jpeg");
    await send();
    await expect(pending).toHaveCount(1);
    await video.pause(1200);
    await pending.getByRole("button", { name: "Cancel" }).click();
    await expect(pending).toHaveCount(0);
    await video.pause(1200);

    await video.chapter("Fail and retry", "Words and buttons appear only when something goes wrong");
    stage = { state: "failed", retryable: true, reason: "transport_unavailable" };
    await pick(page, expect, "afternoon-walk.jpg", "image/jpeg");
    await send();
    await expect(pending.getByText("Not sent")).toBeVisible();
    await video.pause(2000);
    await video.caption("Retry");
    await pending.getByRole("button", { name: "Retry" }).click();
    await expect(pending).toHaveCount(0);
    await video.pause(1500);
    await video.caption(null);

    await video.chapter("Not sure it went", "There is no Retry, so nothing here can send twice");
    stage = { state: "needs_review", retryable: false };
    await pick(page, expect, "afternoon-walk.jpg", "image/jpeg");
    await send();
    await expect(pending.getByText("Check the conversation before sending again")).toBeVisible();
    await video.pause(2500);
  },
};
