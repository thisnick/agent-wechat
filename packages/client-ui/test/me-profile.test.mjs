import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { AvatarCache } from "../src/avatar-cache.ts";
import {
  avatarCropEdge,
  coverOffsetPercent,
  describeStatusVisibility,
  formatProfileRegion,
  halfWidthUnits,
  MAX_PROFILE_IMAGE_BYTES,
  MAX_STATUS_TEXT_UNITS,
  ownQrFilename,
  ProfileImageError,
  readableProfileError,
  renderCroppedImage,
  utf8ByteLength,
} from "../src/me/profile-helpers.ts";

test("halfWidthUnits counts ASCII as 1 and CJK/emoji as 2", () => {
  assert.equal(halfWidthUnits("hello"), 5);
  assert.equal(halfWidthUnits("你好"), 4);
  assert.equal(halfWidthUnits("Hi 你好"), 7);
});

test("utf8ByteLength measures multi-byte UTF-8 accurately", () => {
  assert.equal(utf8ByteLength("hat"), 3);
  assert.equal(utf8ByteLength("小帽子"), 9);
});

test("formatProfileRegion joins non-empty parts cleanly", () => {
  assert.equal(formatProfileRegion({ country: "US", province: "California", city: "San Francisco" }), "US · California · San Francisco");
  assert.equal(formatProfileRegion({ country: "US", province: "", city: "Seattle" }), "US · Seattle");
  assert.equal(formatProfileRegion({ country: "", province: "", city: "" }), "");
});

test("coverOffsetPercent clamps offset into 0..100", () => {
  assert.equal(coverOffsetPercent(0), 50);
  assert.equal(coverOffsetPercent(-10000), 0);
  assert.equal(coverOffsetPercent(10000), 100);
  assert.equal(coverOffsetPercent(50000), 100);
});

test("ownQrFilename sanitizes account display name and picks extension", () => {
  assert.equal(ownQrFilename("Alex Morgan!", "image/png"), "wechat-qr-Alex-Morgan.png");
  assert.equal(ownQrFilename("   ", "image/jpeg"), "wechat-qr-me.jpg");
});

test("readableProfileError maps personal profile API error codes", () => {
  const err = new NativeApiError(400, "gender_cannot_be_cleared", "gender_cannot_be_cleared");
  assert.match(readableProfileError(err), /clearing gender/i);
  const imgErr = new NativeApiError(413, "image_size_limit", "image_size_limit");
  assert.match(readableProfileError(imgErr), /10 MiB/i);
  const localErr = new ProfileImageError("Choose an image that is 10 MiB or smaller.");
  assert.equal(readableProfileError(localErr), "Choose an image that is 10 MiB or smaller.");
  assert.match(readableProfileError(new NativeApiError(400, "invalid_text_status", "invalid_text_status")), /2000 units/i);
  assert.match(readableProfileError(new NativeApiError(502, "text_status_rejected", "text_status_rejected")), /status change/i);
  assert.match(readableProfileError(new NativeApiError(502, "text_status_uncertain", "text_status_uncertain")), /reply was lost/i);
});

test("describeStatusVisibility formats all four audience modes with resolved contact and label names", () => {
  const contacts = [
    { id: "wxid_mei", username: "wxid_mei", displayName: "Mei Chen", nickname: "Mei", labels: [] },
    { id: "wxid_dan", username: "wxid_dan", displayName: "", nickname: "Daniel", labels: [] },
  ];
  const labels = [{ id: 7, name: "Close friends" }];

  assert.match(describeStatusVisibility({ kind: "everyone" }, contacts, labels), /Everyone/i);
  assert.equal(describeStatusVisibility({ kind: "only_me" }, contacts, labels), "Only me");
  assert.equal(describeStatusVisibility({ kind: "visible_to", users: ["wxid_mei"], labelIds: [7] }, contacts, labels), "Only Mei Chen, label Close friends");
  assert.equal(describeStatusVisibility({ kind: "hidden_from", users: ["wxid_dan"], labelIds: [] }, contacts, labels), "Everyone except Daniel");
  assert.equal(MAX_STATUS_TEXT_UNITS, 2000);
});

test("avatarCropEdge preserves small selections without upscaling and caps at 2560 px", () => {
  assert.equal(avatarCropEdge(400, 400, 1), 400);
  assert.equal(avatarCropEdge(1600, 1200, 1), 1200);
  assert.equal(avatarCropEdge(1600, 1200, 2), 600);
  assert.equal(avatarCropEdge(4000, 3000, 1), 2560);
  assert.equal(avatarCropEdge(4000, 3000, 2), 1500);
  assert.equal(avatarCropEdge(10, 10, 20), 1);
});

test("avatar crops keep PNG up to 10 MiB and fall back to JPEG above 10 MiB", async (t) => {
  const previous = globalThis.document;
  t.after(() => {
    if (previous === undefined) delete globalThis.document;
    else globalThis.document = previous;
  });
  const formats = [];
  let pngSize = MAX_PROFILE_IMAGE_BYTES;
  globalThis.document = {
    createElement: () => ({
      getContext: () => ({ fillRect() {}, drawImage() {} }),
      toBlob(callback, type) {
        formats.push(type);
        callback({ type, size: type === "image/png" ? pngSize : 128 });
      },
    }),
  };
  const image = { naturalWidth: 512, naturalHeight: 512 };
  const options = { format: "image/png", stageWidth: 128, stageHeight: 128, outputWidth: 512, outputHeight: 512, zoom: 1, panX: 0, panY: 0 };
  assert.equal((await renderCroppedImage(image, options)).type, "image/png");
  pngSize = MAX_PROFILE_IMAGE_BYTES + 1;
  assert.equal((await renderCroppedImage(image, options)).type, "image/jpeg");
  assert.deepEqual(formats, ["image/png", "image/png", "image/jpeg"]);

  // Oversized JPEG fallback surfaces a readable local ProfileImageError rather than hub-unreachable.
  globalThis.document = {
    createElement: () => ({
      getContext: () => ({ fillRect() {}, drawImage() {} }),
      toBlob(callback, type) {
        callback({ type, size: MAX_PROFILE_IMAGE_BYTES + 1 });
      },
    }),
  };
  await assert.rejects(renderCroppedImage(image, options), (err) => err instanceof ProfileImageError && /10 MiB/i.test(readableProfileError(err)));
});

test("AvatarCache.revalidateOwn fetches via ownAvatar, handles unset, and never calls refreshAvatar", async () => {
  let ownAvatarCalls = 0;
  let refreshCalls = 0;
  let mode = "ok";
  const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47]);
  const client = {
    async avatar() {
      return { bytes: png.buffer.slice(0), contentType: "image/png" };
    },
    async ownAvatar() {
      ownAvatarCalls++;
      if (mode === "unset") throw new NativeApiError(404, "own_avatar_not_set", "own_avatar_not_set");
      if (mode === "transient") throw new NativeApiError(502, "upstream_failed", "upstream_failed");
      return { bytes: png.buffer.slice(0), contentType: "image/png", etag: `"rev-${ownAvatarCalls}"` };
    },
    async refreshAvatar() {
      refreshCalls++;
      return { id: "op-1", state: "running" };
    },
  };

  const cache = new AvatarCache(client);
  try {
    await cache.load("acc", "wxid_self");
    const initialUrl = cache.get("acc", "wxid_self");
    assert.ok(initialUrl.startsWith("blob:"));

    // Remote sync own-avatar update refreshes directly via /profile/avatar without GetContact.
    await cache.revalidateOwn("acc", "wxid_self");
    assert.equal(ownAvatarCalls, 1);
    assert.equal(refreshCalls, 0);
    const updatedUrl = cache.get("acc", "wxid_self");
    assert.ok(updatedUrl.startsWith("blob:"));
    assert.notEqual(updatedUrl, initialUrl);

    // Transient failure preserves visible avatar without pinning an hour-long retry cooldown.
    mode = "transient";
    await cache.revalidateOwn("acc", "wxid_self");
    assert.equal(cache.get("acc", "wxid_self"), updatedUrl);

    // Explicitly unset own avatar clears stale cached URL cleanly.
    mode = "unset";
    await cache.revalidateOwn("acc", "wxid_self");
    assert.equal(cache.get("acc", "wxid_self"), "");
    assert.equal(refreshCalls, 0);
  } finally {
    cache.close();
  }
});
