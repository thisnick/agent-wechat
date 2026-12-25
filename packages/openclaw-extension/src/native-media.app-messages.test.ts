import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, writeFile, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { NativeApiError, type NativeWeChatClient, type NativeMessage, type MediaAsset } from "@agent-wechat/shared";
import { prepareNativeAttachment } from "./native-media.ts";
import { account, message, bytes, hash, asset } from "./native-media.test-helpers.ts";
const quoteMessage = {
  ...message,
  type: 49,
  appMessageType: 57,
  body: "Please explain this",
  quote: { serverId: "18446744073709551615", type: 3, state: "embedded", senderId: "source-author", embeddedImage: true },
} as NativeMessage;
const quoteCore = { channel: { media: { saveMediaBuffer: async () => ({ path: "/managed/quoted.gif" }) } } };
test("application text shares and their quotes need no media lookup and obey recall", async () => {
  const text = "https://example.invalid/shared?a=1&b=2";
  const client = {} as NativeWeChatClient;
  const input = { ...message, type: 49, appMessageType: 1, body: text };
  const prepared = await prepareNativeAttachment({ client, account, message: input, core: {} });
  assert.equal(prepared.body, text);
  assert.equal(prepared.attachment, undefined);
  assert.equal(prepared.pending, false);
  const parent = { ...quoteMessage, quote: { serverId: "42", type: 49, appMessageType: 1, state: "embedded", embeddedImage: false, embeddedText: text } };
  const quoted = await prepareNativeAttachment({ client, account, message: parent, core: {} });
  assert.match(quoted.body, /Quoted text/);
  assert.ok(quoted.body.includes(text));
  const recalled = await prepareNativeAttachment({ client, account, message: { ...input, recall: { observedAt: "2026-10-27T00:00:00Z" } }, core: {} });
  assert.equal(recalled.body, "[Message recalled]");
  assert.ok(!recalled.body.includes(text));
  const suppressed = await prepareNativeAttachment({ client, account, message: { ...parent, quote: { ...parent.quote, state: "recalled" } }, core: {} });
  assert.match(suppressed.body, /Quoted message recalled/);
  assert.ok(!suppressed.body.includes(text));
});
test("upload notices and plain announcements need no attachment transfer", async () => {
  for (const appMessageType of [74, 87]) {
    const body = appMessageType === 74 ? "[File uploading] report.pdf" : "[Group announcement]\nAnnouncement";
    const input = { ...message, type: 49, appMessageType, body };
    const result = await prepareNativeAttachment({ client: {} as NativeWeChatClient, account, message: input, core: {} });
    assert.equal(result.body, body);
    assert.equal(result.attachment, undefined);
    assert.equal(result.pending, false);
    const quoted = await prepareNativeAttachment({
      client: {} as NativeWeChatClient,
      account,
      message: { ...quoteMessage, quote: { serverId: "42", type: 49, appMessageType, state: "embedded", embeddedText: body } },
      core: {},
    });
    assert.ok(quoted.body.includes(body));
  }
});

test("static pins and location-sharing notices never request media or join tracking", async () => {
  const body = "[Location]\nExample park\nLatitude: 12.5\nLongitude: -45.25\nCoordinate system: WGS-84";
  const location = {
    latitude: 12.5,
    longitude: -45.25,
    wechatLatitude: 12.5,
    wechatLongitude: -45.25,
    name: "Example park",
    address: null,
    scale: null,
    mapType: "supplied",
    poiId: null,
    coordinateSystem: "wgs84" as const,
  };
  const client = new Proxy({} as NativeWeChatClient, { get: () => assert.fail("Location context must not access media or tracking") });
  const result = await prepareNativeAttachment({ client, account, message: { ...message, type: 48, body, location }, core: {} });
  assert.equal(result.body, body);
  assert.equal(result.attachment, undefined);
  assert.equal(result.pending, false);
  const notice = "[Location sharing notice]\nSharing location";
  assert.equal(
    (await prepareNativeAttachment({ client, account, message: { ...message, type: 49, appMessageType: 17, body: notice }, core: {} })).body,
    notice,
  );
  const recalled = await prepareNativeAttachment({
    client,
    account,
    message: { ...message, type: 48, body, location, recall: { observedAt: "2026-10-28T00:00:00Z" } },
    core: {},
  });
  assert.equal(recalled.body, "[Message recalled]");
  assert.ok(!recalled.body.includes("12.5"));
});
function embeddedClient(extra: Partial<MediaAsset> = {}) {
  const calls: string[] = [];
  const client = {
    message: async () => assert.fail("Quote rendering must not fetch another message"),
    mediaAssets: async (_account: string, id: string) => {
      calls.push(`assets:${id}`);
      return { items: [asset({ messageId: id, ...extra })] };
    },
    mediaContent: async () => {
      calls.push("bytes");
      return { bytes, contentType: "image/gif" };
    },
    transferMedia: async (_account: string, input: any) => {
      calls.push(`transfer:${input.messageId}`);
      return { id: "job", state: "queued" };
    },
  } as unknown as NativeWeChatClient;
  return { client, calls };
}
test("embedded text and links reach the model with no quote or original lookup", async () => {
  for (const type of [1, 49]) {
    const f = embeddedClient();
    const text = "https://example.com/article?a=1&b=2";
    const input = {
      ...quoteMessage,
      quote: { ...quoteMessage.quote!, type, appMessageType: type === 49 ? 5 : undefined, embeddedImage: false, embeddedText: text },
    };
    const result = await prepareNativeAttachment({ client: f.client, account, message: input, core: {} });
    assert.ok(result.body.includes(text));
    assert.match(result.body, /Please explain this/);
    assert.match(result.body, /embedded in reply/);
    assert.equal(result.quote?.state, "embedded");
    assert.deepEqual(f.calls, []);
    const blocked = await prepareNativeAttachment({ client: f.client, account, message: input, core: {}, allowQuotedMessage: async () => false });
    assert.match(blocked.body, /not permitted/);
    assert.ok(!blocked.body.includes(text));
    assert.deepEqual(f.calls, []);
  }
});
test("embedded quoted images retrieve verified bytes under the parent ID", async () => {
  const f = embeddedClient();
  const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: quoteCore });
  assert.equal(result.mediaPath, "/managed/quoted.gif");
  assert.equal(result.suppliedAssets![0].sha256, hash);
  assert.equal(result.suppliedAssets![0].sourceMessageId, undefined);
  assert.deepEqual(f.calls, ["assets:m", "bytes"]);
  const { buildNativeContext } = await import("./native-history.ts");
  const { nativeDispatchManifest } = await import("./native-prepared-boundary.ts");
  const context = buildNativeContext([], quoteMessage, result);
  const manifest = nativeDispatchManifest({
    message: quoteMessage,
    inputBody: context.inputBody,
    assets: context.assets,
    sessionKey: "s",
    agentId: "agent",
    channelAccountId: "default",
  });
  assert.equal(manifest.assets[0].messageId, "m");
  assert.equal(manifest.assets[0].sourceMessageId, undefined);
});
test("quoted voice, video and files preserve the comment with an unavailable attachment status", async () => {
  for (const type of [34, 43, 49]) {
    const f = embeddedClient();
    const result = await prepareNativeAttachment({
      client: f.client,
      account,
      message: {
        ...quoteMessage,
        quote: {
          ...quoteMessage.quote!,
          type,
          appMessageType: type === 49 ? 6 : undefined,
          state: "unsupported",
          embeddedImage: false,
          embeddedText: type === 49 ? "report.pdf" : undefined,
        },
      },
      core: {},
    });
    assert.match(result.body, /Please explain this/);
    assert.match(result.body, /attachment unavailable/);
    if (type === 49) assert.match(result.body, /report.pdf/);
    assert.equal(result.pending, false);
    assert.equal(result.quote?.state, "unsupported");
    assert.deepEqual(f.calls, []);
  }
});
test("missing, legacy, malformed and recalled embedded quotes never fetch an original", async () => {
  for (const state of [undefined, "missing", "invalid", "resolved", "recalled"]) {
    const f = embeddedClient();
    const result = await prepareNativeAttachment({
      client: f.client,
      account,
      message: { ...quoteMessage, quote: { ...quoteMessage.quote!, state, embeddedImage: false, embeddedText: "must not escape" } },
      core: {},
    });
    assert.match(result.body, /Please explain this/);
    assert.ok(!result.body.includes("must not escape"));
    assert.equal(result.pending, false);
    assert.deepEqual(f.calls, []);
  }
  const f = embeddedClient();
  const absent = await prepareNativeAttachment({ client: f.client, account, message: { ...quoteMessage, quote: undefined }, core: {} });
  assert.match(absent.body, /unavailable/);
  assert.deepEqual(f.calls, []);
});
test("blocked quoted images never reach attachment retrieval", async () => {
  const f = embeddedClient();
  const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: {}, allowQuotedMessage: async () => false });
  assert.match(result.body, /not permitted/);
  assert.deepEqual(f.calls, []);
});
test("pending and expired embedded images preserve the current comment", async () => {
  for (const state of ["pending", "expired"]) {
    const f = embeddedClient({ state });
    const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: {}, waitMs: 0 });
    assert.equal(result.pending, false);
    assert.match(result.body, /Please explain this/);
    assert.match(result.body, new RegExp(state));
    assert.equal(result.attachment?.status, state);
    assert.equal(result.mediaPath, undefined);
    assert.equal(f.calls.filter((call) => call.startsWith("transfer")).length, state === "expired" ? 0 : 1);
  }
});
test("cached quote-owned image bytes remain usable after CDN expiry", async () => {
  const f = embeddedClient({ expiresAt: 1 });
  for (let attempt = 0; attempt < 2; attempt++) {
    const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: quoteCore });
    assert.equal(result.attachment?.status, "ready");
    assert.equal(result.suppliedAssets![0].sourceMessageId, undefined);
  }
  assert.deepEqual(f.calls, ["assets:m", "bytes", "assets:m", "bytes"]);
});
test("forwarded bundles render stored text and unsupported cards never enter the file pipeline", async () => {
  for (const type of [19, 40, 3, 4, 33, 2000]) {
    const result = await prepareNativeAttachment({
      client: {} as NativeWeChatClient,
      account,
      message: { ...quoteMessage, appMessageType: type, body: "[Chat History] Alice: forwarded text" },
      core: {},
    });
    assert.equal(result.pending, false);
    assert.equal(result.attachment, undefined);
    if (type === 19 || type === 40) assert.match(result.body, /Alice: forwarded text/);
    else assert.match(result.body, /Unsupported/);
  }
  const empty40 = await prepareNativeAttachment({
    client: {} as NativeWeChatClient,
    account,
    message: { ...quoteMessage, appMessageType: 40, body: null },
    core: {},
  });
  assert.equal(empty40.pending, false);
  assert.equal(empty40.attachment, undefined);
  assert.match(empty40.body, /Unsupported WeChat app message subtype 40/);
});

test("shared stickers (49/8) reach the model as an image, like a sticker message", async () => {
  const requested: string[] = [];
  const fake = {
    mediaAssets: async (_account: string, id: string) => {
      requested.push(id);
      return { items: [asset({ kind: "sticker" })] };
    },
    mediaContent: async () => ({ bytes, contentType: "image/gif", etag: null, contentRange: null, sourceSha256: null, status: 200 }),
  } satisfies Partial<Pick<NativeWeChatClient, "mediaAssets" | "mediaContent">>;
  const client = fake as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({
    client,
    account,
    message: { ...message, type: 49, appMessageType: 8, body: null },
    core: { channel: { media: { saveMediaBuffer: async () => ({ path: "/managed/shared-sticker.gif" }) } } },
  });
  // The daemon reads the sticker from the stored card under the message's own ID.
  assert.deepEqual(requested, ["m"]);
  assert.equal(result.pending, false);
  assert.equal(result.attachment?.kind, "image");
  assert.equal(result.attachment?.status, "ready");
  assert.equal(result.suppliedAssets?.[0].role, "model_image");
  assert.doesNotMatch(result.body, /Unsupported/);
  // A card whose sticker the daemon can't plan is an unavailable image, not a failed turn.
  const unplanned = {
    mediaAssets: async () => {
      throw new NativeApiError(409, "unsupported_application_media", false);
    },
  } satisfies Partial<Pick<NativeWeChatClient, "mediaAssets">>;
  const unavailable = await prepareNativeAttachment({
    client: unplanned as unknown as NativeWeChatClient,
    account,
    message: { ...message, type: 49, appMessageType: 8, body: null },
    core: {},
  });
  assert.equal(unavailable.pending, false);
  assert.equal(unavailable.attachment?.kind, "image");
  assert.equal(unavailable.attachment?.status, "unsupported");
  assert.equal(unavailable.reason, "unsupported_application_media");
});

const linkMessage = {
  ...message,
  type: 49,
  appMessageType: 5,
  body: "[Link] Shared title\nShared description\nhttps://example.invalid/article",
  link: { title: "Shared title", description: "Shared description", url: "https://example.invalid/article", sourceName: "Publisher" },
} as NativeMessage;
test("shared link previews supply verified thumbnails under the stored parent ID", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-link-preview-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const png = await readFile(new URL("../test/fixtures/native-model.png", import.meta.url));
  const sha256 = createHash("sha256").update(png).digest("hex");
  for (const subtype of [3, 4, 5, 51])
    for (const cached of [false, true]) {
      const calls: string[] = [];
      let ready = cached;
      const metadata = () =>
        asset({
          variant: "thumbnail",
          actualVariant: ready ? "thumbnail" : null,
          state: ready ? "available" : "pending",
          contentType: "image/png",
          filename: "preview.png",
          byteLength: png.length,
          sha256,
          expiresAt: cached ? 1 : null,
          officialWriteback: "unsupported",
        });
      const client = {
        mediaAssets: async (a: string, id: string) => {
          assert.equal(a, "a");
          assert.equal(id, "m");
          calls.push("assets");
          return { items: [metadata()] };
        },
        transferMedia: async (a: string, request: any) => {
          assert.equal(a, "a");
          assert.deepEqual(request, { messageId: "m", assetId: null, quality: "thumbnail" });
          calls.push("transfer");
          ready = true;
          return { id: "job", state: "available" };
        },
        mediaContent: async () => {
          calls.push("bytes");
          return { bytes: png, contentType: "image/png" };
        },
      } as unknown as NativeWeChatClient;
      const result = await prepareNativeAttachment({
        client,
        account,
        message: { ...linkMessage, appMessageType: subtype },
        cfg: {},
        core: {
          channel: {
            media: {
              saveMediaBuffer: async (buffer: Buffer) => {
                const path = join(directory, `${subtype}-${cached}.png`);
                await writeFile(path, buffer);
                return { path };
              },
            },
          },
        },
      });
      assert.equal(result.pending, false);
      assert.equal(result.attachment?.status, "ready");
      assert.equal(result.attachment.kind, "image");
      assert.equal(result.variant, "thumbnail");
      assert.match(result.body, /Shared title\nShared description\nhttps:\/\/example.invalid\/article/);
      assert.equal(result.suppliedAssets![0].role, "model_image");
      assert.equal(result.suppliedAssets![0].sha256, sha256);
      assert.deepEqual(await readFile(result.mediaPath!), png);
      assert.equal(calls.includes("transfer"), !cached);
      const { buildNativeContext } = await import("./native-history.ts");
      const { nativeDispatchManifest } = await import("./native-prepared-boundary.ts");
      const context = buildNativeContext([], linkMessage, result);
      const manifest = nativeDispatchManifest({
        message: linkMessage,
        inputBody: context.inputBody,
        assets: context.assets,
        sessionKey: "s",
        agentId: "agent",
        channelAccountId: "default",
      });
      assert.equal(manifest.assets[0].messageId, "m");
      assert.equal(manifest.assets[0].sourceMessageId, undefined);
      const changed = nativeDispatchManifest({
        message: { ...linkMessage, link: { ...linkMessage.link!, title: "Changed" } },
        inputBody: context.inputBody,
        sessionKey: "s",
        agentId: "agent",
        channelAccountId: "default",
      });
      assert.notEqual(manifest.newInputs[0].contentSha256, changed.newInputs[0].contentSha256);
    }
});
const channelsMessage = {
  ...message,
  type: 49,
  appMessageType: 51,
  body: "[Channels video] Publisher: Synthetic post (1:36)",
  link: { title: null, description: "Synthetic post", url: null, sourceName: "Publisher", durationSeconds: 96 },
} as NativeMessage;
test("Channels cards give agents the post text and cover; only the media tools fetch the video", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-channels-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const png = await readFile(new URL("../test/fixtures/native-model.png", import.meta.url));
  const video = new Uint8Array([0, 0, 0, 16, 102, 116, 121, 112, 105, 115, 111, 109, 0, 0, 2, 0]);
  const digest = (value: Uint8Array) => createHash("sha256").update(value).digest("hex");
  const saveMediaBuffer = async (buffer: Buffer) => {
    const path = join(directory, `${digest(buffer)}.bin`);
    await writeFile(path, buffer);
    return { path };
  };
  const saveMediaStream: any = async (stream: AsyncIterable<Uint8Array>) => {
    const chunks: Buffer[] = [];
    for await (const chunk of stream) chunks.push(Buffer.from(chunk));
    return { id: "video", size: Buffer.concat(chunks).length, ...(await saveMediaBuffer(Buffer.concat(chunks))) };
  };
  const cover = (ready: boolean) =>
    asset({
      id: "cover",
      kind: "image",
      variant: "thumbnail",
      actualVariant: ready ? "thumbnail" : null,
      state: ready ? "available" : "pending",
      contentType: "image/png",
      filename: "link-preview",
      byteLength: png.length,
      sha256: digest(png),
      officialWriteback: "unsupported",
    });
  const clip = (ready: boolean) =>
    asset({
      id: "clip",
      kind: "video",
      variant: "normal",
      actualVariant: ready ? "normal" : null,
      state: ready ? "available" : "pending",
      contentType: ready ? "video/mp4" : null,
      filename: "channels-video.mp4",
      byteLength: ready ? video.length : null,
      sha256: ready ? digest(video) : null,
      animationFrames: null,
      officialWriteback: "unsupported",
    });

  // Inbound delivery: text from the daemon, the cover as a preview, no video transfer.
  let coverReady = false;
  const inbound: string[] = [];
  const inboundClient = {
    mediaAssets: async () => ({ items: [cover(coverReady), clip(false)] }),
    transferMedia: async (_: string, request: any) => {
      inbound.push(request.quality);
      coverReady = true;
      return { id: "job", state: "available" };
    },
    mediaContent: async (_: string, id: string) => {
      assert.equal(id, "cover");
      return { bytes: png, contentType: "image/png" };
    },
  } as unknown as NativeWeChatClient;
  const preview = await prepareNativeAttachment({
    client: inboundClient,
    account,
    message: channelsMessage,
    cfg: {},
    core: { channel: { media: { saveMediaBuffer } } },
  });
  assert.deepEqual(inbound, ["thumbnail"]);
  assert.equal(preview.attachment?.kind, "image");
  assert.equal(preview.variant, "thumbnail");
  assert.match(preview.body, /^\[Channels video\] Publisher: Synthetic post \(1:36\)\n\[Video not downloaded: call wechat_media/);
  assert.doesNotMatch(preview.body, /\[Link\]|support\.weixin|update/);

  // Media tools: the same card retrieves the post's video.
  let videoReady = false;
  const tool: any[] = [];
  const toolClient = {
    mediaAssets: async () => ({ items: [cover(true), clip(videoReady)] }),
    transferMedia: async (_: string, request: any) => {
      tool.push(request);
      videoReady = true;
      return { id: "job", state: "available" };
    },
    mediaContent: async (_: string, id: string) => {
      assert.equal(id, "cover", "Videos stream into managed storage");
      return { bytes: png, contentType: "image/png" };
    },
    mediaContentStream: async (_: string, id: string) => {
      assert.equal(id, "clip");
      return {
        contentType: "video/mp4",
        stream: (async function* () {
          yield video;
        })(),
        cancel: async () => {},
      };
    },
  } as unknown as NativeWeChatClient;
  const fetched = await prepareNativeAttachment({
    client: toolClient,
    account,
    message: channelsMessage,
    cfg: {},
    channelsVideo: true,
    core: { channel: { media: { saveMediaBuffer } } },
    saveMediaStream,
  });
  assert.deepEqual(tool, [{ messageId: "m", assetId: null, quality: "normal" }]);
  assert.equal(fetched.attachment?.kind, "video");
  assert.equal(fetched.attachment?.status, "ready");
  assert.deepEqual(new Uint8Array(await readFile(fetched.attachment!.path!)), video);
  assert.match(fetched.body, /^\[Channels video\] Publisher: Synthetic post \(1:36\)\n/);

  // Asking the tools for a thumbnail still returns the cover.
  const thumbnail = await prepareNativeAttachment({
    client: toolClient,
    account,
    message: channelsMessage,
    cfg: {},
    channelsVideo: true,
    quality: "thumbnail",
    core: { channel: { media: { saveMediaBuffer } } },
    saveMediaStream,
  });
  assert.equal(thumbnail.attachment?.kind, "image");
  assert.equal(thumbnail.variant, "thumbnail");
  assert.equal(tool.length, 1);
});
test("optional absent, pending, expired and failed link previews preserve card text", async () => {
  for (const state of ["absent", "pending", "expired", "unsupported", "failed", "api-error"]) {
    let transfers = 0;
    const client = {
      mediaAssets: async () => {
        if (state === "api-error") throw new NativeApiError(503, "transport_unavailable", true);
        return { items: state === "absent" ? [] : [asset({ variant: "thumbnail", actualVariant: null, state: state === "failed" ? "pending" : state })] };
      },
      transferMedia: async () => {
        transfers++;
        return { id: "job", state: state === "failed" ? "failed" : "queued", retryable: false, reason: "media_integrity_failed" };
      },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message: linkMessage, core: {}, waitMs: 0, download: state !== "absent" });
    assert.equal(result.pending, false);
    assert.equal(result.mediaPath, undefined);
    assert.equal(result.suppliedAssets, undefined);
    assert.match(result.body, /Shared title\nShared description\nhttps:\/\/example.invalid\/article/);
    assert.equal(result.attachment?.status, state === "pending" ? "pending" : ["expired", "unsupported"].includes(state) ? state : "unavailable");
    assert.equal(transfers, ["pending", "failed"].includes(state) ? 1 : 0);
  }
  const unsupported = await prepareNativeAttachment({ client: {} as NativeWeChatClient, account, message: linkMessage, core: {}, quality: "original" });
  assert.equal(unsupported.attachment?.status, "unsupported");
  assert.match(unsupported.body, /Shared title/);
});
test("link previews cannot hide identity, integrity, cancellation or access failures", async () => {
  for (const change of [{ accountId: "foreign" }, { messageId: "foreign" }, { sha256: "0".repeat(64) }]) {
    const client = {
      mediaAssets: async () => ({ items: [asset({ variant: "thumbnail", actualVariant: "thumbnail", ...change })] }),
      mediaContent: async () => ({ bytes, contentType: "image/gif" }),
    } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message: linkMessage, core: {} }), /identity|integrity/);
  }
  let guards = 0,
    transfers = 0;
  const client = {
    mediaAssets: async () => ({ items: [] }),
    transferMedia: async () => {
      transfers++;
      throw Error("must not transfer");
    },
  } as unknown as NativeWeChatClient;
  await assert.rejects(
    prepareNativeAttachment({
      client,
      account,
      message: linkMessage,
      core: {},
      beforeMediaAccess: async () => {
        if (++guards > 1) throw Error("access revoked");
      },
    }),
    /access revoked/,
  );
  assert.equal(transfers, 0);
  const controller = new AbortController();
  controller.abort();
  await assert.rejects(prepareNativeAttachment({ client, account, message: linkMessage, core: {}, signal: controller.signal }));
});
test("recalled or replaced link sources never restore their original metadata through preview fallback", async () => {
  for (const code of ["message_recalled", "media_identity_unavailable", "media_source_changed"]) {
    const client = {
      mediaAssets: async () => {
        throw new NativeApiError(410, code);
      },
    } as unknown as NativeWeChatClient;
    if (code === "message_recalled") {
      await assert.rejects(prepareNativeAttachment({ client, account, message: linkMessage, core: {} }), /message_recalled/);
    } else {
      const result = await prepareNativeAttachment({ client, account, message: linkMessage, core: {} });
      assert.equal(result.reason, code);
      assert.ok(!result.body.includes("Shared title"));
      assert.ok(!result.body.includes("example.invalid/article"));
    }
  }
  const client = {
    mediaAssets: async () => ({ items: [asset({ state: "recalled", variant: "thumbnail", actualVariant: null })] }),
  } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({ client, account, message: linkMessage, core: {} });
  assert.equal(result.body, "[Message recalled]");
  assert.equal(result.reason, "message_recalled");
});
