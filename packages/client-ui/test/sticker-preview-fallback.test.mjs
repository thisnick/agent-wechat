import test from "node:test";
import assert from "node:assert/strict";
import { StickerJobError } from "../src/sticker-jobs.ts";
import { loadStickerPreview, loadStickerTileAsset, stickerRepresentation } from "../src/sticker-tile-media.ts";

test("WXGF needs a browser preview, while GIF can use its original", () => {
  const wxgf = { contentType: "image/x-wxgf" };
  const gif = { contentType: "image/gif", preview: {} };
  assert.equal(stickerRepresentation(wxgf, false), null);
  assert.equal(stickerRepresentation({ ...wxgf, preview: {} }, false), "preview");
  assert.equal(stickerRepresentation(gif, false), "original");
  assert.equal(stickerRepresentation(gif, true), "preview");
});

const account = "account-1",
  pack = "pack-1";
const tile = (id) => ({ id, original: null, thumbnail: { id: `sticker_preview_${id}`, state: "pending" } });
const original = (id) => ({ id: `original_${id}`, state: "available" });
const available = { id: "archive", state: "available" };
const failed = { id: "archive", state: "failed", reason: "media_not_cached" };

async function afterPreviewFailure(client, item, expectedError = StickerJobError) {
  const signal = new AbortController().signal;
  const preview = await loadStickerTileAsset(client, account, item, pack, false, signal);
  assert.equal(preview, item.thumbnail);
  await assert.rejects(loadStickerPreview(client, account, preview.id, signal), expectedError);
  return loadStickerTileAsset(client, account, item, pack, true, signal);
}

test("failed pack thumbnails share an archive and each tile resolves its own original", async () => {
  const packRequests = [],
    previewRequests = [],
    mediaReads = [];
  const slowLookupStarted = Promise.withResolvers(),
    slowLookup = Promise.withResolvers();
  let archiveReady = false;
  const client = {
    async downloadSticker(owner, input, _key, signal) {
      assert.equal(owner, account);
      if (input.assetId) {
        previewRequests.push(input.assetId);
        return input.assetId === "sticker_preview_first" ? failed : available;
      }
      packRequests.push(input);
      assert.equal(signal, undefined);
      archiveReady = true;
      return available;
    },
    async mediaAsset(owner, id) {
      mediaReads.push([owner, id]);
      return { id, state: "pending" };
    },
    async stickerPackItem(owner, product, id, language, signal) {
      assert.deepEqual([owner, product, language], [account, pack, "en"]);
      assert.equal(signal.aborted, false);
      if (archiveReady) return { original: original(id) };
      if (id === "second") {
        slowLookupStarted.resolve();
        return slowLookup.promise;
      }
      await slowLookupStarted.promise;
      return { original: null };
    },
  };

  const first = afterPreviewFailure(client, tile("first"));
  const second = afterPreviewFailure(client, tile("second"), { message: "sticker_preview_unavailable" });
  assert.deepEqual(await first, original("first"));
  // This lookup saw a missing original before the archive finished.
  slowLookup.resolve({ original: null });
  assert.deepEqual(await second, original("second"));
  assert.deepEqual(mediaReads, [[account, "sticker_preview_second"]]);
  assert.deepEqual(previewRequests.sort(), ["sticker_preview_first", "sticker_preview_second"]);
  assert.deepEqual(packRequests, [{ packId: pack }]);

  // A later fallback finds the original without another pack download.
  assert.deepEqual(await loadStickerTileAsset(client, account, tile("third"), pack, true, new AbortController().signal), original("third"));
  assert.equal(packRequests.length, 1);
});

test("a failed fallback ends for every waiting tile without starting another download", async () => {
  let attempts = 0,
    itemReads = 0;
  const client = {
    async downloadSticker(_account, input) {
      if (!input.assetId) {
        assert.deepEqual(input, { packId: pack });
        attempts++;
      }
      return failed;
    },
    async stickerPackItem() {
      itemReads++;
      return { original: null };
    },
  };

  await Promise.all(["first", "second"].map((id) => assert.rejects(afterPreviewFailure(client, tile(id)), StickerJobError)));
  assert.equal(attempts, 1);
  assert.equal(itemReads, 2);
});

test("unmounting one tile leaves the shared pack download running for the other tile", async () => {
  const started = Promise.withResolvers(),
    archive = Promise.withResolvers();
  const controller = new AbortController();
  const reads = [],
    requests = [];
  let archiveReady = false;
  const client = {
    async downloadSticker(owner, input, _key, signal) {
      requests.push([owner, input, signal]);
      started.resolve();
      return archive.promise;
    },
    async stickerPackItem(_account, _pack, id) {
      reads.push(id);
      return { original: archiveReady ? original(id) : null };
    },
  };
  const first = loadStickerTileAsset(client, account, tile("first"), pack, true, controller.signal);
  await started.promise;
  const second = loadStickerTileAsset(client, account, tile("second"), pack, true, new AbortController().signal);
  controller.abort();
  archiveReady = true;
  archive.resolve(available);
  await assert.rejects(first, { name: "AbortError" });
  assert.deepEqual(await second, original("second"));
  assert.deepEqual(reads, ["first", "second"]);
  assert.deepEqual(requests, [[account, { packId: pack }, undefined]]);
});
