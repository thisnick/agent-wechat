import { readFile } from "node:fs/promises";
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

// Synthetic media responses exercise the real picker, dialogs and composer.
// Native protocol/profile acceptance is covered independently in the isolated lab.
async function stickerFixtures(page, cold = false) {
  await page.route(/\/capabilities$/, async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, json: { ...(await response.json()), stickers: true } });
  });
  const gif = await readFile(new URL("../../native-client-rust/crates/wechat-simulator/fixtures/sticker.gif", import.meta.url));
  const ids = Array.from({ length: cold ? 48 : 8 }, (_, index) => String(index + 1).padStart(32, "0"));
  const asset = (id) => ({
    id: `sticker-${id}`,
    accountId: ACCOUNT.id,
    messageId: null,
    kind: "sticker",
    variant: "original",
    actualVariant: "original",
    state: "available",
    contentType: "image/gif",
    byteLength: gif.length,
    sha256: "a".repeat(64),
    filename: `${id}.gif`,
    retryable: false,
    contentUrl: `/v1/accounts/${ACCOUNT.id}/media/sticker-${id}/content`,
    officialWriteback: "complete",
  });
  const pack = (id, name, added) => ({
    id,
    name,
    description: "A little encouragement for everyday conversations.",
    membership: added ? "added" : "not_added",
    contentReadiness: "available",
    eligible: true,
    stickerCount: 8,
    icon: asset(id),
    cover: null,
  });
  const packs = [pack("pack.cats", "Cozy cats", true), pack("pack.vibes", "Good vibes", true), pack("pack.hello", "Little hellos", false)];
  const downloaded = new Set();
  const saved = {
    items: ids.slice(0, cold ? 48 : 6).map((id) => ({ id, caption: null, original: cold ? null : asset(id) })),
    revision: "b".repeat(64),
    freshness: "profile",
  };
  const imports = new Map();
  await page.route(/\/media-jobs\/scene-add(?:-\d+)?$/, (route) => {
    const job = imports.get(new URL(route.request().url()).pathname.split("/").pop());
    const id = job.stickerId;
    saved.items = [{ id, caption: job.caption, original: asset(id) }, ...saved.items.filter((item) => item.id !== id)];
    saved.revision = "c".repeat(64);
    return route.fulfill({ json: { id: job.id, kind: "sticker_saved", state: "available", result: { profileWriteback: "complete" } } });
  });
  await page.route(/\/custom-stickers(?:\/[^/?]+)?(?:\?.*)?$/, (route) => {
    const tail = new URL(route.request().url()).pathname.split("/custom-stickers")[1];
    if (route.request().method() === "POST") {
      const request = route.request();
      const preparationId = request.postDataJSON().source.preparationId;
      if (tail || !/^prep-scene(?:-\d+)?$/.test(preparationId) || !request.headers()["idempotency-key"])
        return route.fulfill({ status: 400, json: { error: { code: "invalid_sticker_source" } } });
      if ([...imports.values()].some((job) => job.preparationId === preparationId)) throw Error("The UI submitted a successful import twice");
      const sequence = imports.size + 1,
        id = sequence === 1 ? "scene-add" : `scene-add-${sequence}`;
      imports.set(id, {
        id,
        preparationId,
        stickerId: String(100 + sequence).padStart(32, "0"),
        caption: sequence === 1 ? "Imported sticker" : `Imported sticker ${sequence}`,
      });
      return route.fulfill({ status: 202, json: { id, kind: "sticker_saved", state: "queued" } });
    }
    if (route.request().method() === "PATCH") {
      const moving = tail.slice(1),
        after = route.request().postDataJSON().position.afterId;
      const item = saved.items.find((item) => item.id === moving);
      const rest = saved.items.filter((item) => item.id !== moving);
      rest.splice(after === null ? 0 : rest.findIndex((item) => item.id === after) + 1, 0, item);
      saved.items = rest;
      return route.fulfill({ status: 202, json: { id: "scene-move", kind: "sticker_saved", state: "available", result: { profileWriteback: "complete" } } });
    }
    const item = saved.items.find((item) => item.id === tail.slice(1));
    return route.fulfill({ json: tail ? { ...item, original: !cold || downloaded.has(item.id) ? asset(item.id) : null } : saved });
  });
  await page.route(/\/sticker-packs(?:\/[^/?]+(?:\/stickers)?)?(?:\?.*)?$/, (route) => {
    const url = new URL(route.request().url()),
      rest = url.pathname.split("/sticker-packs")[1];
    if (rest.endsWith("/stickers")) {
      const packId = rest.split("/")[1];
      const captions = ["Hello!", "Thank you", "You got this", "Nice work", "Yes!", "Good night", "Please", "Cheers"];
      return route.fulfill({
        json: {
          packId,
          items: ids.map((id, index) => ({
            id,
            packId,
            ordinal: index + 1,
            caption: captions[index],
            captions: [],
            original: cold ? null : asset(id),
            thumbnail: cold
              ? {
                  ...asset(id),
                  id: `sticker_preview_${id}`,
                  state: downloaded.has(`sticker_preview_${id}`) ? "available" : "pending",
                }
              : null,
          })),
        },
      });
    }
    if (rest) return route.fulfill({ json: packs.find((pack) => pack.id === rest.slice(1)) });
    return route.fulfill({
      json: {
        items: url.searchParams.get("membership") === "added" ? packs.filter((pack) => pack.membership === "added") : packs,
        nextCursor: null,
        coverage: url.searchParams.has("membership") ? "account_added" : "available_feed",
      },
    });
  });
  await page.route(/\/sticker-downloads$/, (route) => {
    const input = route.request().postDataJSON();
    downloaded.add(input.assetId || input.stickerId);
    return route.fulfill({ status: 202, json: { id: "scene-download", state: "available" } });
  });
  await page.route(/\/media\/sticker_preview_[^/]+$/, (route) =>
    route.fulfill({ json: { ...asset("preview"), id: new URL(route.request().url()).pathname.split("/").pop() } }),
  );
  await page.route(/\/media\/sticker(?:-|_preview_)[^/]+\/content(?:\?.*)?$/, (route) => route.fulfill({ body: gif, contentType: "image/gif" }));
}

// Files the import scenes drop, and what the mocked hub knows about each. Files with
// a `file` are real fixtures the UI measures itself; the PNGs are drawn in the page.
const stickerGif = "../../native-client-rust/crates/wechat-simulator/fixtures/sticker.gif";
const importSources = {
  "afternoon-walk.mp4": {
    kind: "video",
    type: "video/mp4",
    width: 1280,
    height: 858,
    durationMs: 4000,
    file: "../../../docs/demo/gallery/fixtures/media/afternoon-walk.mp4",
  },
  "photo.png": { kind: "image", type: "image/png", width: 800, height: 600 },
  "poster.png": { kind: "image", type: "image/png", width: 1600, height: 1200 },
  "wave-1.gif": { kind: "gif", type: "image/gif", width: 96, height: 96, durationMs: 1000, file: stickerGif },
  "wave-2.gif": { kind: "gif", type: "image/gif", width: 96, height: 96, durationMs: 1000, file: stickerGif },
};

/**
 * Uploads and preparations that follow the hub's rules closely enough to show real
 * sizes: images keep their size unless shrunk, video defaults to 240 px and 10 fps, and
 * results over 1 MiB, 200 frames or 10 s fail with the hub's codes. Returns the requests.
 */
async function stickerPreparations(page) {
  const gif = await readFile(new URL(stickerGif, import.meta.url));
  const requests = [];
  await page.route(/\/uploads$/, (route) => {
    const name = /filename="([^"]+)"/.exec(route.request().postDataBuffer()?.toString("latin1") ?? "")?.[1] ?? "unknown";
    return route.fulfill({
      json: {
        id: `source-${name}`,
        name,
        mediaType: importSources[name]?.type ?? "application/octet-stream",
        byteLength: 1,
        sha256: "d".repeat(64),
        createdAt: "2026-01-01T00:00:00Z",
      },
    });
  });
  await page.route(/\/sticker-preparations$/, (route) => {
    const input = route.request().postDataJSON();
    requests.push(input);
    const id = requests.length === 1 ? "prep-scene" : `prep-scene-${requests.length}`;
    const fail = (reason) => route.fulfill({ json: { id, kind: "sticker_prepare", state: "failed", phase: "preparing", reason, retryable: false } });
    const source = importSources[input.sourceId.replace(/^source-/, "")];
    const video = source.kind === "video",
      longest = Math.max(source.width, source.height);
    if (!video && input.fps !== null) return fail("sticker_option_unsupported");
    if (!video && input.maxEdge === null && longest > 1024) return fail("sticker_adjustment_required");
    const scale = Math.min(1, (input.maxEdge ?? (video ? 240 : longest)) / longest);
    const width = Math.round(source.width * scale),
      height = Math.round(source.height * scale);
    const durationMs = input.trim?.durationMs ?? source.durationMs ?? 0;
    const frames = video ? Math.ceil(((input.fps ?? 10) * durationMs) / 1000) : source.kind === "gif" ? 2 : 1;
    if (frames > 200 || durationMs > 10_000) return fail("sticker_adjustment_required");
    const byteLength = source.kind === "gif" && scale === 1 && !input.trim ? gif.length : Math.round(width * height * frames * (video ? 0.12 : 0.6));
    if (byteLength > 1024 * 1024) return fail("sticker_output_size_limit");
    const asset = { id: `sticker-prepared-${id}`, state: "available", contentType: "image/gif", sha256: "a".repeat(64), byteLength };
    return route.fulfill({
      json: {
        id,
        kind: "sticker_prepare",
        state: "available",
        result: {
          id,
          sourceId: input.sourceId,
          original: asset,
          preview: asset,
          contactSheet: asset,
          width,
          height,
          durationMs,
          transformations: [],
          warnings: [],
          expiresAt: 9999999999,
        },
      },
    });
  });
  return requests;
}

async function dropStickerFiles(page, names) {
  const files = await Promise.all(
    names.map(async (name) => {
      const source = importSources[name];
      return {
        name,
        type: source.type,
        width: source.width,
        height: source.height,
        encoded: source.file ? (await readFile(new URL(source.file, import.meta.url))).toString("base64") : null,
      };
    }),
  );
  await page.locator(".sticker-tray").evaluate(async (tray, files) => {
    const transfer = new DataTransfer();
    for (const file of files) {
      let blob;
      if (file.encoded) blob = new Blob([Uint8Array.from(atob(file.encoded), (c) => c.charCodeAt(0))]);
      else {
        const canvas = new OffscreenCanvas(file.width, file.height),
          context = canvas.getContext("2d");
        context.fillStyle = "#9fd3b8";
        context.fillRect(0, 0, file.width, file.height);
        blob = await canvas.convertToBlob({ type: "image/png" });
      }
      transfer.items.add(new File([blob], file.name, { type: file.type }));
    }
    tray.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: transfer }));
  }, files);
}

/** The whole-pixel point at `x`, `y` of a box, as fractions of its width and height. */
function pointIn(box, x, y) {
  return { x: Math.round(box.x + box.width * x), y: Math.round(box.y + box.height * y) };
}

/**
 * Moves the pointer from `start` to `end` in eight steps of whole pixels, as a mouse
 * reports them. The drag preview follows the pointer on its own compositor layer. With
 * Playwright's `steps`, the pointer passes fractional positions, and the preview's edges
 * in the final frame differed slightly from run to run, depending on which of those
 * positions had been drawn.
 */
async function glide(page, start, end) {
  for (let step = 1; step <= 8; step++) {
    await page.mouse.move(Math.round(start.x + ((end.x - start.x) * step) / 8), Math.round(start.y + ((end.y - start.y) * step) / 8));
  }
}

export const stickerScenes = [
  "picker",
  "edit",
  "dragging",
  "packs",
  "pack-detail",
  "import",
  "import-adjust",
  "import-saved",
  "import-retry",
  "lazy-loading",
  "loading",
].map((mode) => ({
  name: `stickers-${mode}`,
  route: "chat",
  description: {
    loading: "Added pack contents show loading until the response arrives, with empty state only after an empty response.",
    "lazy-loading": "Missing Saved originals and pack thumbnails load on visibility, including after scrolling.",
    picker: "Composer-anchored Saved picker with labeled added-pack tabs.",
    edit: "Saved edit mode stays inside the composer tray with removal, visible drag feedback, Escape cancellation and keyboard placement.",
    dragging: "Holding a Saved sticker shows its existing image under the pointer, dims the source and marks its drop position without staging a send.",
    packs: "Official pack browser shows added and available packs in one dialog.",
    "pack-detail": "Official pack detail has complete contents, captions, membership and a copyable ID.",
    import:
      "Add to Saved shows each prepared file with its size, bytes and length, a size slider with a phone-size mark, a note when an image is shrunk to 1024 px, and smoothness, start and length for video, with one primary Add action.",
    "import-adjust":
      "Moving a slider prepares again after a pause, returns to an earlier setting without preparing it again, keeps Add off until the row matches its controls, and explains a result too large to send.",
    "import-saved": "A completed asynchronous import closes the dialog and selects Saved without reopening the picker or resubmitting the item.",
    "import-retry": "A partial import keeps its per-file results open; retry submits only the remaining item before returning to Saved.",
  }[mode],
  viewports: ["desktop", "narrow", "compact"],
  // These imports end on the Saved picker with one more sticker in it.
  coveredBy: { "import-saved": "stickers-picker", "import-retry": "stickers-picker" }[mode],
  preservePointer: mode === "dragging",
  setup: standardWorld,
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  prepare: async ({ page }) => stickerFixtures(page, mode === "lazy-loading"),
  ready: async ({ page, expect }) => {
    await expect(page.getByText("I booked the place near the station")).toBeVisible();
  },
  actions: async ({ page, expect }) => {
    await page.getByRole("button", { name: "Stickers", exact: true }).click();
    await expect(page.getByRole("region", { name: "Sticker picker" })).toBeVisible();
    await expect(page.getByRole("tab", { name: "Cozy cats" })).toBeVisible();
    if (mode === "loading") {
      let finish;
      const response = new Promise((resolve) => {
        finish = resolve;
      });
      await page.route(/\/sticker-packs\/pack.cats\/stickers(?:\?.*)?$/, async (route) => {
        await response;
        await route.fulfill({ json: { packId: "pack.cats", items: [] } });
      });
      await page.getByRole("tab", { name: "Cozy cats" }).click();
      await expect(page.getByRole("region", { name: "Sticker picker" }).getByRole("status")).toHaveText("Loading stickers…");
      await expect(page.getByText("No stickers here yet")).toHaveCount(0);
      finish();
      await expect(page.getByRole("region", { name: "Sticker picker" }).getByRole("status")).toHaveText("No stickers here yet");
      await page.getByRole("tab", { name: "Cozy cats" }).click();
      await expect(page.getByRole("region", { name: "Sticker picker" }).getByRole("status")).toHaveText("No stickers here yet");
      let finishNext;
      const nextResponse = new Promise((resolve) => {
        finishNext = resolve;
      });
      await page.route(/\/sticker-packs\/pack.vibes\/stickers(?:\?.*)?$/, async (route) => {
        await nextResponse;
        await route.fulfill({ json: { packId: "pack.vibes", items: [] } });
      });
      await page.getByRole("tab", { name: "Good vibes" }).click();
      await expect(page.getByRole("region", { name: "Sticker picker" }).getByRole("status")).toHaveText("Loading stickers…");
      await expect(page.getByText("No stickers here yet")).toHaveCount(0);
      finishNext();
      await expect(page.getByRole("region", { name: "Sticker picker" }).getByRole("status")).toHaveText("No stickers here yet");
    }
    if (mode === "lazy-loading") {
      await expect(page.locator(".sticker-cell img").first()).toBeVisible();
      await expect.poll(() => page.locator(".sticker-cell img").count()).toBeGreaterThan(3);
      expect(await page.locator(".sticker-cell img").count()).toBeLessThan(25);
      await page.locator(".sticker-cell").nth(24).scrollIntoViewIfNeeded();
      await expect(page.locator(".sticker-cell").nth(24).locator("img")).toBeVisible();
      // Verify React preview-error wiring on Good vibes: failing thumbnails fire
      // StickerImage's onPreviewError, rerun StickerTileImage's effect, and share one pack download.
      let vibesArchiveReady = false;
      const vibesPreviewAttempts = [],
        vibesFallbackDownloads = [];
      const vibesGif = await readFile(new URL(stickerGif, import.meta.url));
      const vibesAsset = (id) => ({
        id: `sticker-vibes-${id}`,
        accountId: ACCOUNT.id,
        messageId: null,
        kind: "sticker",
        variant: "original",
        actualVariant: "original",
        state: "available",
        contentType: "image/gif",
        byteLength: vibesGif.length,
        sha256: "a".repeat(64),
        filename: `${id}.gif`,
        retryable: false,
        contentUrl: `/v1/accounts/${ACCOUNT.id}/media/sticker-vibes-${id}/content`,
        officialWriteback: "complete",
      });
      const vibesIds = Array.from({ length: 12 }, (_, index) => String(index + 1).padStart(32, "0"));
      const vibesItem = (id, index) => ({
        id,
        packId: "pack.vibes",
        ordinal: index + 1,
        caption: null,
        captions: [],
        original: vibesArchiveReady ? vibesAsset(id) : null,
        thumbnail: { ...vibesAsset(id), id: `sticker_preview_vibes_${id}`, state: "pending" },
      });
      const vibesListRoute = (route) => route.fulfill({ json: { packId: "pack.vibes", items: vibesIds.map(vibesItem) } });
      const vibesItemRoute = (route) => {
        const id = new URL(route.request().url()).pathname.split("/").pop();
        return route.fulfill({ json: vibesItem(id, Math.max(0, vibesIds.indexOf(id))) });
      };
      const vibesDownloadRoute = (route) => {
        const input = route.request().postDataJSON();
        if (input.assetId?.startsWith("sticker_preview_vibes_")) {
          vibesPreviewAttempts.push(input.assetId);
          const odd = Number(input.assetId.slice(-1)) % 2 === 1;
          return route.fulfill({
            status: 202,
            json: odd ? { id: "scene-preview-fail", state: "failed", reason: "media_not_cached" } : { id: "scene-preview-pending", state: "available" },
          });
        }
        if (input.packId === "pack.vibes") {
          vibesFallbackDownloads.push(input);
          vibesArchiveReady = true;
          return route.fulfill({ status: 202, json: { id: "scene-pack-fallback", state: "available" } });
        }
        return route.fallback();
      };
      const vibesMediaRoute = (route) =>
        route.fulfill({ json: { ...vibesAsset("preview"), id: new URL(route.request().url()).pathname.split("/").pop(), state: "pending" } });
      await page.route(/\/sticker-packs\/pack\.vibes\/stickers(?:\?.*)?$/, vibesListRoute);
      await page.route(/\/sticker-packs\/pack\.vibes\/stickers\/[^/?]+(?:\?.*)?$/, vibesItemRoute);
      await page.route(/\/sticker-downloads$/, vibesDownloadRoute);
      await page.route(/\/media\/sticker_preview_vibes_[^/]+$/, vibesMediaRoute);
      await page.getByRole("tab", { name: "Good vibes" }).click();
      await expect(page.locator(".sticker-cell img").first()).toBeVisible();
      await expect.poll(() => page.locator(".sticker-cell img").count()).toBeGreaterThan(3);
      expect(vibesPreviewAttempts.length).toBeGreaterThan(3);
      expect(vibesFallbackDownloads).toEqual([{ packId: "pack.vibes" }]);
      // Switch tabs before unrouting so remaining Good vibes tiles unmount cleanly
      // and reset .sticker-tabs scrollLeft so narrow/compact captures stay unchanged.
      await page.getByRole("tab", { name: "Cozy cats" }).click();
      await page.locator(".sticker-tabs").evaluate((el) => {
        el.scrollLeft = 0;
      });
      await page.unroute(/\/sticker-packs\/pack\.vibes\/stickers(?:\?.*)?$/, vibesListRoute);
      await page.unroute(/\/sticker-packs\/pack\.vibes\/stickers\/[^/?]+(?:\?.*)?$/, vibesItemRoute);
      await page.unroute(/\/sticker-downloads$/, vibesDownloadRoute);
      await page.unroute(/\/media\/sticker_preview_vibes_[^/]+$/, vibesMediaRoute);
      await page.locator(".sticker-grid").evaluate((el) => (el.scrollTop = 0));
      await expect(page.locator(".sticker-cell img").first()).toBeVisible();
      expect(await page.locator(".sticker-cell img").count()).toBeLessThan(48);
      await page.locator(".sticker-cell").last().scrollIntoViewIfNeeded();
      await expect(page.locator(".sticker-cell").last().locator("img")).toBeVisible();
      await expect(page.locator(".sticker-draft")).toHaveCount(0);
      await page.locator(".sticker-grid").evaluate((el) => (el.scrollTop = 0));
    }
    if (mode === "edit" || mode === "dragging") {
      await expect(page.getByRole("button", { name: "Edit", exact: true })).toBeEnabled();
      if (mode === "edit") await page.getByRole("button", { name: "Edit", exact: true }).click();
      const first = page.locator(".sticker-cell").first(),
        last = page.locator(".sticker-cell").last();
      await expect(first.locator("img")).toBeVisible();
      const moving = await first.getAttribute("data-sticker-id"),
        src = await first.locator("img").getAttribute("src");
      const start = pointIn(await first.boundingBox(), 1 / 2, 1 / 3);
      await page.mouse.move(start.x, start.y);
      await page.mouse.down();
      await expect(page.getByText("Drag to reorder")).toBeVisible();
      const to = await last.boundingBox(),
        end = { x: Math.round(to.x + to.width - 4), y: Math.round(to.y + to.height / 3) },
        ghost = page.locator(".sticker-drag-preview");
      await glide(page, start, end);
      await expect(ghost).toBeVisible();
      await expect(ghost).toHaveAttribute("data-sticker-drag-id", moving);
      await expect(ghost.locator("img")).toHaveAttribute("src", src);
      await expect(first).toHaveClass(/is-drag-source/);
      await expect(last).toHaveAttribute("data-drop-side", "after");
      const previewBox = await ghost.boundingBox();
      expect(previewBox.x).toBeLessThan(end.x);
      expect(previewBox.x + previewBox.width).toBeGreaterThan(end.x);
      await expect(page.locator(".sticker-draft")).toHaveCount(0);
      if (mode === "edit") {
        await page.keyboard.press("Escape");
        await expect(ghost).toHaveCount(0);
        await page.mouse.up();
        await expect(page.locator(".sticker-cell").first()).toHaveAttribute("data-sticker-id", moving);
        await expect(page.getByRole("region", { name: "Sticker picker" })).toBeVisible();
        await page.mouse.move(start.x, start.y);
        await page.mouse.down();
        await glide(page, start, end);
        await page.mouse.up();
        await expect(ghost).toHaveCount(0);
        await expect(page.locator(".sticker-cell").last()).toHaveAttribute("data-sticker-id", moving);
        await expect(page.locator(".sticker-draft")).toHaveCount(0);
        await page.getByRole("button", { name: "Done", exact: true }).focus();
        await page.keyboard.press("Enter");
        await page.locator(".sticker-tile").first().focus();
        await page.keyboard.press("Enter");
        await expect(page.locator(".sticker-draft")).toHaveCount(1);
        await page.locator(".sticker-draft button").click();
        await page.getByRole("button", { name: "Stickers", exact: true }).click();
        await expect(page.getByRole("button", { name: "Edit", exact: true })).toBeEnabled();
        await page.getByRole("button", { name: "Edit", exact: true }).click();
      }
    }
    if (mode === "packs" || mode === "pack-detail") {
      await page.getByRole("button", { name: "Browse packs", exact: true }).click();
      await expect(page.getByRole("dialog", { name: "Browse packs" })).toBeVisible();
      if (mode === "pack-detail") {
        let detailReads = 0;
        page.on("request", (request) => {
          if (new URL(request.url()).pathname.includes("/sticker-packs/pack.hello")) detailReads++;
        });
        await page.getByRole("button", { name: /Little hellos Preview pack/ }).click();
        await expect(page.getByRole("dialog", { name: "Little hellos" })).toBeVisible();
        const initialReads = detailReads;
        expect(initialReads).toBe(2);
        await page.getByRole("button", { name: "Back", exact: true }).click();
        await page.getByRole("button", { name: /Little hellos Preview pack/ }).click();
        await expect(page.getByRole("dialog", { name: "Little hellos" })).toBeVisible();
        expect(detailReads).toBe(initialReads);
        await page.locator(".sticker-pack-item").first().click();
        await expect(page.locator(".sticker-draft")).toHaveCount(0);
        await expect(page.locator(".sticker-detail-cover img")).toBeVisible();
      }
    }
    if (mode.startsWith("import")) {
      if (mode === "import-saved") await page.getByRole("tab", { name: "Cozy cats" }).click();
      const prepared = await stickerPreparations(page);
      const files = {
        import: ["afternoon-walk.mp4", "photo.png", "poster.png", "wave-1.gif"],
        "import-adjust": ["afternoon-walk.mp4"],
        "import-retry": ["wave-1.gif", "wave-2.gif"],
      }[mode] ?? ["wave-1.gif"];
      await dropStickerFiles(page, files);
      await expect(page.locator(".composer-attachments")).toHaveCount(0);
      const dialog = page.getByRole("dialog", { name: "Add to Saved" });
      await expect(dialog.getByRole("button", { name: "Done", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: `Add ${files.length}`, exact: true })).toBeEnabled();
      const options = (name) => dialog.getByRole("group", { name: `Options for ${name}` });
      const requestFor = (name) => prepared.find((request) => request.sourceId === `source-${name}`);
      if (mode === "import") {
        const video = options("afternoon-walk.mp4");
        await expect(video.getByRole("slider", { name: "Size" })).toHaveAttribute("aria-valuetext", "240 pixels");
        await expect(video.getByRole("slider", { name: "Smoothness" })).toHaveAttribute("aria-valuetext", "10 frames per second");
        await expect(video.getByRole("slider", { name: "Start" })).toHaveAttribute("aria-valuetext", "0.0 seconds");
        await expect(video.getByRole("slider", { name: "Length" })).toHaveAttribute("aria-valuetext", "4.0 seconds");
        await expect(options("photo.png").getByRole("slider", { name: "Size" })).toHaveAttribute("aria-valuetext", "Original size, 800 pixels");
        await expect(options("poster.png").getByRole("slider", { name: "Size" })).toHaveAttribute("aria-valuetext", "1024 pixels");
        await expect(options("poster.png").getByText("Shrunk to WeChat's 1024 px limit.")).toBeVisible();
        await expect(options("wave-1.gif").getByRole("slider")).toHaveCount(0);
        for (const text of ["240 × 161 · 181 KB · 4.0s", "800 × 600 · 281 KB", "1024 × 768 · 461 KB", "96 × 96 · 5 KB · 1.0s"])
          await expect(dialog.getByText(text, { exact: true })).toBeVisible();
        expect(prepared).toHaveLength(4);
        expect(requestFor("afternoon-walk.mp4")).toMatchObject({ fit: false, maxEdge: 240, fps: 10, trim: null });
        expect(requestFor("photo.png")).toMatchObject({ fit: false, maxEdge: null, fps: null, trim: null });
        expect(requestFor("poster.png")).toMatchObject({ fit: false, maxEdge: 1024, fps: null, trim: null });
        expect(requestFor("wave-1.gif")).toMatchObject({ fit: false, maxEdge: null, fps: null, trim: null });
        await dialog.locator(".sticker-import-list").evaluate((list) => {
          list.scrollTop = 0;
        });
      }
      if (mode === "import-adjust") {
        const size = dialog.getByRole("slider", { name: "Size" }),
          add = dialog.locator(".sticker-add-submit");
        await expect(dialog.getByText("240 × 161 · 181 KB · 4.0s", { exact: true })).toBeVisible();
        await size.focus();
        for (let step = 0; step < 4; step++) await page.keyboard.press("ArrowRight");
        await expect(size).toHaveAttribute("aria-valuetext", "640 pixels");
        await expect(add).toBeDisabled();
        await expect(dialog.getByRole("alert")).toHaveText(/^Too large to send/);
        // Only the size the slider rested on was prepared, not the stops passed on the way.
        expect(prepared).toHaveLength(2);
        expect(prepared[1]).toMatchObject({ maxEdge: 640, fps: 10, trim: null });
        for (let step = 0; step < 4; step++) await page.keyboard.press("ArrowLeft");
        await expect(add).toHaveText("Add 1");
        await expect(add).toBeEnabled();
        await expect(dialog.getByRole("alert")).toHaveCount(0);
        await dialog.getByRole("slider", { name: "Smoothness" }).focus();
        await page.keyboard.press("ArrowRight");
        await expect(dialog.getByText("240 × 161 · 217 KB · 4.0s", { exact: true })).toBeVisible();
        await dialog.getByRole("slider", { name: "Length" }).focus();
        for (let step = 0; step < 10; step++) await page.keyboard.press("ArrowLeft");
        await expect(dialog.getByText("240 × 161 · 163 KB · 3.0s", { exact: true })).toBeVisible();
        // Returning to 240 px reused its result, so only the two new settings were prepared.
        expect(prepared).toHaveLength(4);
        expect(prepared[2]).toMatchObject({ maxEdge: 240, fps: 12, trim: null });
        expect(prepared[3]).toMatchObject({ maxEdge: 240, fps: 12, trim: { startMs: 0, durationMs: 3000 } });
        await size.focus();
        await page.keyboard.press("End");
        await expect(size).toHaveAttribute("aria-valuetext", "1024 pixels");
        await expect(dialog.getByRole("alert")).toHaveText(/^Too large to send/);
        await expect(add).toBeDisabled();
        await size.blur();
      }
      if (mode === "import-saved") {
        let finish;
        await page.route(/\/media-jobs\/scene-add$/, async (route) => {
          await new Promise((resolve) => {
            finish = resolve;
          });
          await route.fallback();
        });
        await page.getByRole("button", { name: "Add 1", exact: true }).click();
        await expect(dialog.getByRole("button", { name: "Saving…", exact: true })).toBeDisabled();
        await dialog.press("Escape");
        await expect(dialog).toBeVisible();
        await expect.poll(() => typeof finish).toBe("function");
        finish();
        await expect(dialog).toHaveCount(0);
        await expect(page.getByRole("tab", { name: "Saved", exact: true })).toHaveAttribute("aria-selected", "true");
        await expect(page.locator(".sticker-cell")).toHaveCount(7);
        await expect(page.getByRole("button", { name: "Imported sticker", exact: true })).toBeVisible();
        await expect(page.locator(".sticker-draft")).toHaveCount(0);
        await expect(page.getByRole("alert")).toHaveCount(0);
      }
      if (mode === "import-retry") {
        let attempts = 0,
          retryKey;
        await page.route(/\/custom-stickers$/, async (route) => {
          const request = route.request();
          if (request.method() === "POST" && request.postDataJSON().source.preparationId === "prep-scene-2") {
            attempts++;
            if (attempts === 1) {
              retryKey = request.headers()["idempotency-key"];
              return route.fulfill({ status: 503, json: { error: { code: "service_unavailable" } } });
            }
            expect(request.headers()["idempotency-key"]).toBe(retryKey);
          }
          await route.fallback();
        });
        await dialog.getByRole("button", { name: "Add 2", exact: true }).click();
        await expect(dialog.getByText("Added", { exact: true })).toHaveCount(1);
        await expect(dialog.getByRole("alert")).toHaveCount(1);
        await expect(dialog.getByRole("button", { name: "Add 1", exact: true })).toBeEnabled();
        await dialog.getByRole("button", { name: "Add 1", exact: true }).click();
        await expect(dialog).toHaveCount(0);
        await expect(page.locator(".sticker-cell")).toHaveCount(8);
        expect(attempts).toBe(2);
        await expect(page.locator(".sticker-draft")).toHaveCount(0);
      }
    }
  },
}));
