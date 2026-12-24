// Visual and end-to-end scenes for unreceived sends recovered via Check status (404) and same-key Retry.
import { readFile } from "node:fs/promises";
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

const FIXTURE_FILES = {
  "afternoon-walk.jpg": { mimeType: "image/jpeg", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg" },
  "afternoon-walk-compressed.jpg": { mimeType: "image/jpeg", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk-compressed.jpg" },
  "channels-cover.jpg": { mimeType: "image/jpeg", path: "./fixtures/channels-cover.jpg" },
  "launch-notes.txt": { mimeType: "text/plain", path: "../../../docs/demo/gallery/fixtures/media/launch-notes.txt" },
};

async function stageFiles(page, names) {
  await page.locator("input.attachment-input").setInputFiles(
    await Promise.all(
      names.map(async (name, index) => {
        const spec = FIXTURE_FILES[name];
        const dot = name.lastIndexOf(".");
        const uniqueName = dot > 0 ? `${name.slice(0, dot)}-${index + 1}${name.slice(dot)}` : `${name}-${index + 1}`;
        return {
          name: uniqueName,
          mimeType: spec.mimeType,
          buffer: await readFile(new URL(spec.path, import.meta.url)),
        };
      }),
    ),
  );
}

async function expectScrolledToLatest(page, expect) {
  await expect(page.locator(".messages .media-frame.is-loading, .messages .media-frame-spinner")).toHaveCount(0);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const imgs = [...document.querySelectorAll(".messages img")];
        return imgs.every((img) => img.complete && img.naturalWidth > 0);
      }),
    )
    .toBe(true);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const el = document.querySelector(".messages");
        if (!el) return Number.POSITIVE_INFINITY;
        return el.scrollHeight - el.scrollTop - el.clientHeight;
      }),
    )
    .toBeLessThanOrEqual(8);
}

async function runUnreceivedCheckFlow(page, expect) {
  const uploads = [];
  const posts = [];
  const failedOnceKeys = new Set();

  await page.route(/\/v1\/accounts\/[^/]+\/uploads$/, async (route) => {
    if (route.request().method() === "POST") uploads.push(route.request().url());
    return route.continue();
  });

  await page.route(/\/v1\/accounts\/[^/]+\/sends$/, async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    const headers = route.request().headers();
    const key = headers["idempotency-key"];
    const body = route.request().postDataJSON();
    posts.push({ key, body, url: route.request().url(), headers });
    if (key && !failedOnceKeys.has(key)) {
      failedOnceKeys.add(key);
      return route.fulfill({
        status: 503,
        contentType: "application/json",
        body: JSON.stringify({ error: { code: "profile_busy", retryable: true } }),
      });
    }
    return route.continue();
  });

  // 1. Text send fails with 503 profile_busy.
  await page.getByRole("textbox", { name: "Message" }).fill("Sending the updated itinerary");
  await page.locator("button.send-btn").click();
  await expect(page.locator('[data-send-state="uncertain"]')).toHaveCount(1);

  // 2. Single file send fails with 503 profile_busy after uploading.
  await stageFiles(page, ["launch-notes.txt"]);
  await expect(page.locator("button.send-btn")).toBeEnabled();
  await page.locator("button.send-btn").click();
  await expect(page.locator('[data-media-state="checking"]')).toHaveCount(1);

  // 3. Three-photo batch send fails with 503 profile_busy after uploading all three items.
  await stageFiles(page, ["afternoon-walk.jpg", "afternoon-walk-compressed.jpg", "channels-cover.jpg"]);
  const sendAsSet = page.getByRole("region", { name: "Staged attachments" }).getByRole("checkbox", { name: "Send as a set" });
  await expect(sendAsSet).toBeEnabled();
  await sendAsSet.check();
  await expect(page.locator("button.send-btn")).toBeEnabled();
  await page.locator("button.send-btn").click();
  await expect(page.locator('[data-media-state="checking"][data-media-batch="true"]')).toHaveCount(1);

  await expect(page.getByText("Check the conversation before sending again")).toHaveCount(3);
  await expect(page.getByText("This profile is busy right now. Try again in a moment.")).toHaveCount(3);
  await expect(page.getByRole("button", { name: "Check status", exact: true })).toHaveCount(3);
  await expect(page.getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);

  // Check status on all three hits the real simulator hub, which returns 404 not_found.
  for (let remaining = 3; remaining > 0; remaining -= 1) {
    await page.getByRole("button", { name: "Check status", exact: true }).first().click();
    await expect(page.getByRole("button", { name: "Check status", exact: true })).toHaveCount(remaining - 1);
  }

  await expect(page.getByText("Not received by the hub. You can try again.")).toHaveCount(3);
  await expect(page.getByRole("button", { name: "Retry", exact: true })).toHaveCount(3);
  await expect(page.getByRole("button", { name: "Dismiss", exact: true })).toHaveCount(3);
  await expect(page.locator('[data-send-state="failed"]')).toHaveCount(1);
  await expect(page.locator('[data-media-state="failed"]')).toHaveCount(2);
  await expectScrolledToLatest(page, expect);

  return { uploads, posts };
}

export const sendRetryScenes = [
  {
    name: "send-not-received",
    route: "chat",
    description:
      "A text, a file, and a photo batch whose submissions failed with profile_busy and then returned 404 on Check status, showing the failed state with Retry and Dismiss.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await runUnreceivedCheckFlow(page, expect);
    },
  },
  {
    name: "send-not-received-retry",
    route: "chat",
    description:
      "Retrying unreceived text, file, and batch sends reuses their original idempotency keys and uploads, including when a delayed first request lands before Retry.",
    viewports: ["desktop"],
    coveredBy: "send-not-received",
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      const { uploads, posts } = await runUnreceivedCheckFlow(page, expect);
      const uploadsBeforeRetry = uploads.length;
      expect(uploadsBeforeRetry).toBe(4);
      expect(posts).toHaveLength(3);

      // Simulate the delayed first text request landing on the real hub after the 404 check and before Retry.
      const textPost = posts.find((entry) => !("kind" in entry.body));
      expect(textPost).toBeTruthy();
      const delayedHeaders = {
        "content-type": "application/json",
        "idempotency-key": textPost.key,
      };
      if (textPost.headers.authorization) delayedHeaders.authorization = textPost.headers.authorization;
      const delayedResponse = await page.request.post(textPost.url, {
        headers: delayedHeaders,
        data: textPost.body,
      });
      expect(delayedResponse.status()).toBe(202);

      // Retry all three sends; each must reuse its original idempotency key and uploaded sourceId(s).
      for (let remaining = 3; remaining > 0; remaining -= 1) {
        await page.getByRole("button", { name: "Retry", exact: true }).first().click();
        await expect(page.getByRole("button", { name: "Retry", exact: true })).toHaveCount(remaining - 1);
      }

      await expect(page.locator("[data-send-state]")).toHaveCount(0);
      await expect(page.locator("[data-media-state]")).toHaveCount(0);
      expect(uploads.length).toBe(uploadsBeforeRetry);
      expect(posts).toHaveLength(6);

      const byKey = new Map();
      for (const entry of posts) {
        const list = byKey.get(entry.key) ?? [];
        list.push(entry.body);
        byKey.set(entry.key, list);
      }
      expect(byKey.size).toBe(3);
      for (const bodies of byKey.values()) {
        expect(bodies).toHaveLength(2);
        expect(bodies[1]).toEqual(bodies[0]);
      }

      // The text send landed once before Retry and replayed cleanly on Retry, so it appears exactly once.
      await expect(page.locator(".message.own").filter({ hasText: "Sending the updated itinerary" })).toHaveCount(1);
    },
  },
];
