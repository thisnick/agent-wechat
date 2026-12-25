// Small palette PNG standard-copy preservation and separate-mode photo forwarding
// (`original` kept automatically when the resolved source is original; `standard`
// kept when only a standard copy exists), run as the real `wx` executable against
// the simulator.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { join } from "node:path";

async function waitMediaSend(client, waitFor, label, jobId) {
  return waitFor(
    label,
    async () => {
      const job = await client.job("personal", jobId);
      assert.ok(!["failed", "cancelled", "needs_review"].includes(job.state), job.reason);
      return job.state === "accepted" && job.result?.messageIds?.length && job;
    },
    60000,
  );
}

async function forwardSeparate(cli, client, waitFor, label, messageId, key) {
  const op = await cli("messages", "forward", "filehelper", messageId, "--from", "sim_mei", "--mode", "separate", "--idempotency-key", key, "--detach");
  const done = await waitFor(
    label,
    async () => {
      const current = await client.operation("personal", op.id);
      assert.ok(!["failed", "cancelled", "needs_review"].includes(current.state), JSON.stringify(current.result));
      return current.state === "succeeded" && current.result?.items?.[0]?.localMessageId && current;
    },
    60000,
  );
  return done.result.items[0].localMessageId;
}

export async function checkForwardAndPalettePng({ cli, client, waitFor, repository, standardJpegMessageId, originalJpegMessageId, originalJpegBytes }) {
  const palettePath = join(repository, "packages/native-client-rust/crates/wechat-core/tests/fixtures/send-images/palette-banner.png");
  const palettePng = await readFile(palettePath);
  const paletteHash = createHash("sha256").update(palettePng).digest("hex");

  // 1. Standard send of a compact palette PNG keeps a compact PNG standard copy (no original).
  const pngStdJob = await cli("messages", "send", "sim_mei", "--image", palettePath, "--idempotency-key", "palette-png-standard", "--detach");
  const pngStdDone = await waitMediaSend(client, waitFor, "palette PNG standard accepted", pngStdJob.id);
  assert.equal(pngStdDone.result.imagePreparation.originalAdvertised, false);
  const pngStdMsgId = pngStdDone.result.messageIds[0];
  const pngStdAssets = (await client.mediaAssets("personal", pngStdMsgId)).items;
  assert.equal(
    pngStdAssets.some((asset) => asset.variant === "original"),
    false,
  );
  const pngStdCopy = await client.mediaContent("personal", pngStdAssets.find((asset) => asset.variant === "standard").id);
  assert.equal(pngStdCopy.contentType, "image/png");
  assert.ok(pngStdCopy.bytes.length <= palettePng.length);

  // 2. Original send of a compact palette PNG keeps exact original PNG and a compact PNG standard copy.
  const pngOrigJob = await cli(
    "messages",
    "send",
    "sim_mei",
    "--image",
    palettePath,
    "--image-quality",
    "original",
    "--idempotency-key",
    "palette-png-original",
    "--detach",
  );
  const pngOrigDone = await waitMediaSend(client, waitFor, "palette PNG original accepted", pngOrigJob.id);
  assert.equal(pngOrigDone.result.imagePreparation.originalAdvertised, true);
  assert.equal(pngOrigDone.result.imagePreparation.sourcePreserved, true);
  assert.equal(pngOrigDone.result.imagePreparation.sentOriginalSha256, paletteHash);
  const pngOrigMsgId = pngOrigDone.result.messageIds[0];
  const pngOrigAssets = (await client.mediaAssets("personal", pngOrigMsgId)).items;
  const pngOrigStdCopy = await client.mediaContent("personal", pngOrigAssets.find((asset) => asset.variant === "standard").id);
  assert.equal(pngOrigStdCopy.contentType, "image/png");
  assert.ok(pngOrigStdCopy.bytes.length <= palettePng.length);

  // 3. Separate forward of original palette PNG -> recipient gets original PNG + compact PNG standard copy.
  const fwdPngOrigId = await forwardSeparate(cli, client, waitFor, "separate forward of original palette PNG", pngOrigMsgId, "fwd-sep-png-orig");
  const fwdPngOrigAssets = (await client.mediaAssets("personal", fwdPngOrigId)).items;
  const fwdPngOrig = fwdPngOrigAssets.find((asset) => asset.variant === "original");
  assert.equal(fwdPngOrig?.state, "available");
  assert.deepEqual((await client.mediaContent("personal", fwdPngOrig.id)).bytes, new Uint8Array(palettePng));
  const fwdPngOrigStd = await client.mediaContent("personal", fwdPngOrigAssets.find((asset) => asset.variant === "standard").id);
  assert.equal(fwdPngOrigStd.contentType, "image/png");
  assert.ok(fwdPngOrigStd.bytes.length <= palettePng.length);

  // 4. Separate forward of standard-only palette PNG -> no original advertised, compact PNG standard copy kept.
  const fwdPngStdId = await forwardSeparate(cli, client, waitFor, "separate forward of standard palette PNG", pngStdMsgId, "fwd-sep-png-std");
  const fwdPngStdAssets = (await client.mediaAssets("personal", fwdPngStdId)).items;
  assert.equal(
    fwdPngStdAssets.some((asset) => asset.variant === "original"),
    false,
  );
  const fwdPngStdCopy = await client.mediaContent("personal", fwdPngStdAssets.find((asset) => asset.variant === "standard").id);
  assert.equal(fwdPngStdCopy.contentType, "image/png");
  assert.ok(fwdPngStdCopy.bytes.length <= palettePng.length);

  // 5. Separate forward of original 50 MP JPEG -> recipient gets exact original JPEG + JPEG standard copy.
  const fwdJpegOrigId = await forwardSeparate(cli, client, waitFor, "separate forward of original JPEG", originalJpegMessageId, "fwd-sep-jpeg-orig");
  const fwdJpegOrigAssets = (await client.mediaAssets("personal", fwdJpegOrigId)).items;
  const fwdJpegOrig = fwdJpegOrigAssets.find((asset) => asset.variant === "original");
  assert.equal(fwdJpegOrig?.state, "available");
  assert.deepEqual((await client.mediaContent("personal", fwdJpegOrig.id)).bytes, new Uint8Array(originalJpegBytes));
  const fwdJpegOrigStd = await client.mediaContent("personal", fwdJpegOrigAssets.find((asset) => asset.variant === "standard").id);
  assert.equal(fwdJpegOrigStd.contentType, "image/jpeg");

  // 6. Separate forward of standard-only 50 MP JPEG -> no original advertised, JPEG standard copy kept.
  const fwdJpegStdId = await forwardSeparate(cli, client, waitFor, "separate forward of standard JPEG", standardJpegMessageId, "fwd-sep-jpeg-std");
  const fwdJpegStdAssets = (await client.mediaAssets("personal", fwdJpegStdId)).items;
  assert.equal(
    fwdJpegStdAssets.some((asset) => asset.variant === "original"),
    false,
  );
  const fwdJpegStdCopy = await client.mediaContent("personal", fwdJpegStdAssets.find((asset) => asset.variant === "standard").id);
  assert.equal(fwdJpegStdCopy.contentType, "image/jpeg");
}
