import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { IncomingMedia, MediaInbox } from "../src/media-inbox.ts";
const asset = (variant, state = "pending") => ({
  id: variant,
  accountId: "a",
  messageId: "m",
  variant,
  autoDownloadAllowed: variant === "standard",
  state,
  actualVariant: state === "available" ? variant : null,
  retryable: state === "pending",
});
const tick = () => new Promise((done) => setTimeout(done, 0));

test("conversation and viewer share discovery, transfer and progress without requesting originals automatically", async (t) => {
  let reads = 0,
    complete = false;
  const transfers = [];
  const model = new IncomingMedia(
    {
      mediaAssets: async () => {
        reads++;
        return {
          items: [asset("standard", complete ? "available" : "pending"), asset("original")],
        };
      },
      transferMedia: async (_account, input) => {
        transfers.push(input);
        return { id: "job", state: "downloading" };
      },
      job: async () => {
        complete = true;
        return { id: "job", state: "available" };
      },
    },
    "a",
    "m",
    0,
  );
  t.after(() => model.close());
  await Promise.all([model.load(), model.load()]);
  assert.equal(reads, 1);
  const standard = model.snapshot().assets[0];
  await Promise.all([model.retrieve(standard), model.retrieve(standard)]);
  assert.equal(transfers.length, 1);
  assert.equal(transfers[0].quality, "standard");
  assert.equal(model.snapshot().assets[0].state, "available");
  assert.equal(model.working(standard), false);
  model.ensure(model.snapshot().assets[0]);
  await tick();
  assert.equal(transfers.length, 1);
});
test("media notifications refresh only known matching assets, scoped to their account", async (t) => {
  const reads = [];
  const inbox = new MediaInbox({
    mediaAssets: async (account, message) => {
      reads.push([account, message]);
      return { items: [{ ...asset("standard"), id: `${account}:${message}` }] };
    },
  });
  t.after(() => inbox.close());
  const a = inbox.get("a", "m");
  assert.equal(inbox.get("a", "m"), a);
  assert.notEqual(inbox.get("b", "m"), a);
  await a.load();
  await inbox.get("b", "m").load();
  reads.length = 0;
  inbox.ready("a:m");
  await tick();
  assert.deepEqual(reads, [["a", "m"]]);
});
test("a transfer error does not loop automatic requests or restart on reopening the viewer", async (t) => {
  let calls = 0;
  const model = new IncomingMedia(
    {
      transferMedia: async () => {
        calls++;
        throw new Error("offline");
      },
    },
    "a",
    "m",
  );
  t.after(() => model.close());
  model.ensure(asset("standard"));
  await tick();
  model.ensure(asset("standard"));
  await tick();
  assert.equal(calls, 1);
  assert.match(model.snapshot().error, /reach the agent-wechat hub/);
  await model.retrieve(asset("standard"));
  assert.equal(calls, 2);
});

test("automatic requests obey hub policy while manual requests can exceed it", async (t) => {
  const transfers = [];
  const model = new IncomingMedia(
    {
      transferMedia: async (_account, request) => {
        transfers.push(request);
        return { id: request.assetId, state: "available" };
      },
      mediaAssets: async () => ({ items: [] }),
    },
    "a",
    "m",
    0,
  );
  t.after(() => model.close());
  const large = { ...asset("standard"), autoDownloadAllowed: false };
  model.ensure(large);
  model.ensure({ ...asset("original"), autoDownloadAllowed: false });
  await tick();
  assert.equal(transfers.length, 0);
  model.ensure({ ...asset("thumbnail"), autoDownloadAllowed: true });
  await tick();
  assert.equal(transfers[0].quality, "thumbnail");
  await model.retrieve(large);
  assert.equal(transfers[1].quality, "standard");
});

test("settings changes invalidate inactive media policy without fetching hidden chats", async (t) => {
  let allowed = true,
    reads = 0,
    transfers = 0;
  const inbox = new MediaInbox({
    mediaAssets: async () => {
      reads++;
      return {
        items: [{ ...asset("standard"), autoDownloadAllowed: allowed }],
      };
    },
    transferMedia: async () => {
      transfers++;
      return { id: "job", state: "available" };
    },
  });
  t.after(() => inbox.close());
  const model = inbox.get("a", "m");
  await model.load();
  const stale = model.snapshot().assets[0];
  allowed = false;
  inbox.refreshAccount("a");
  assert.equal(reads, 1);
  assert.equal(model.snapshot().loaded, false);
  model.ensure(stale);
  await tick();
  assert.equal(transfers, 0);
  await model.load();
  assert.equal(reads, 2);
  assert.equal(model.snapshot().assets[0].autoDownloadAllowed, false);
});

test("a late discovery cannot restore superseded automatic download permission", async (t) => {
  let finish,
    reads = 0;
  const inbox = new MediaInbox({
    mediaAssets: async () => {
      reads++;
      if (reads === 1)
        return new Promise((resolve) => {
          finish = resolve;
        });
      return { items: [{ ...asset("standard"), autoDownloadAllowed: false }] };
    },
  });
  t.after(() => inbox.close());
  const model = inbox.get("a", "m");
  const loading = model.load();
  inbox.refreshAccount("a");
  const reopened = model.load();
  finish({ items: [asset("standard")] });
  await Promise.all([loading, reopened]);
  await tick();
  assert.equal(reads, 2);
  assert.equal(model.snapshot().loaded, true);
  assert.equal(model.snapshot().assets[0].autoDownloadAllowed, false);
});

test("a failed download is not restarted automatically, but Retry requests it again", async (t) => {
  const transfers = [];
  const model = new IncomingMedia(
    {
      transferMedia: async (_account, request) => {
        transfers.push(request);
        return { id: "fresh", state: "available" };
      },
      mediaAssets: async () => ({ items: [] }),
    },
    "a",
    "m",
    0,
  );
  t.after(() => model.close());
  const failed = {
    ...asset("original"),
    kind: "sticker",
    state: "failed",
    reason: "sticker_source_dns_not_public",
    retryable: true,
    autoDownloadAllowed: true,
  };
  model.ensure(failed);
  model.ensure({ ...failed, state: "cancelled" });
  await tick();
  assert.equal(transfers.length, 0);
  await model.retrieve(failed);
  assert.deepEqual(transfers, [{ messageId: "m", assetId: "original", quality: "original" }]);
});

test("Retry runs a cancelled download again when the hub returns the ended job", async (t) => {
  const calls = [];
  const model = new IncomingMedia(
    {
      transferMedia: async () => {
        calls.push("transfer");
        return { id: "job", state: "cancelled", retryable: true };
      },
      retryJob: async (_account, id) => {
        calls.push(`retry:${id}`);
        return { id, state: "queued", retryable: false };
      },
      job: async (_account, id) => ({ id, state: "available" }),
      mediaAssets: async () => ({ items: [] }),
    },
    "a",
    "m",
    0,
  );
  t.after(() => model.close());
  await model.retrieve({ ...asset("original"), state: "cancelled", retryable: true });
  assert.deepEqual(calls, ["transfer", "retry:job"]);
  assert.equal(model.snapshot().jobs.original.state, "available");
});

test("an automatic request never reruns a job the hub reports as cancelled", async (t) => {
  const calls = [];
  const model = new IncomingMedia(
    {
      transferMedia: async () => {
        calls.push("transfer");
        return { id: "job", state: "cancelled", retryable: true };
      },
      retryJob: async () => {
        calls.push("retry");
        return { id: "job", state: "queued" };
      },
      mediaAssets: async () => ({ items: [] }),
    },
    "a",
    "m",
    0,
  );
  t.after(() => model.close());
  // The saved list still says pending, but the job was cancelled meanwhile.
  model.ensure({ ...asset("standard"), autoDownloadAllowed: true });
  await tick();
  await tick();
  assert.deepEqual(calls, ["transfer"]);
});

test("a chat-history item lists and fetches its copies on the item's own routes", async (t) => {
  const lookups = [];
  const transfers = [];
  const inbox = new MediaInbox({
    mediaAssets: async () => assert.fail("item copies are not a message's attachments"),
    transferMedia: async () => assert.fail("item copies are not a message's attachments"),
    chatHistoryItemMedia: async (account, message, item) => {
      lookups.push([account, message, item]);
      return { items: [{ ...asset("thumbnail"), itemId: item }] };
    },
    transferChatHistoryItemMedia: async (account, item, input) => {
      transfers.push([account, item, input]);
      return { id: "job", state: "available" };
    },
  });
  t.after(() => inbox.close());
  const item = inbox.get("a", "m", "4_0");
  assert.equal(inbox.get("a", "m", "4_0"), item);
  assert.notEqual(inbox.get("a", "m", "4_1"), item);
  assert.notEqual(inbox.get("a", "m"), item);
  await item.load();
  assert.deepEqual(lookups, [["a", "m", "4_0"]]);
  await item.retrieve(item.snapshot().assets[0]);
  assert.deepEqual(transfers, [["a", "4_0", { messageId: "m", assetId: "thumbnail", quality: "thumbnail" }]]);
  // Invalidating the message drops its items' models too.
  inbox.invalidateMessage("a", "m");
  assert.notEqual(inbox.get("a", "m", "4_0"), item);
});

/** A picture whose downloads stay queued, and each request with who is looking. */
function queuedPicture(
  t,
  { transfer = async (_account, request) => ({ id: `job-${request.assetId}`, state: "queued" }), job, itemId, interval = 5, hubQueued = false } = {},
) {
  const queued = hubQueued ? { autoDownloadAllowed: true, retryable: false, jobId: "automatic" } : {};
  const asked = [];
  const transferMedia = (account, request, view) => {
    asked.push([request.assetId, view]);
    return transfer(account, request, view);
  };
  const model = new IncomingMedia(
    {
      mediaAssets: async () => ({
        items: [
          { ...asset("standard"), ...queued },
          { ...asset("thumbnail"), autoDownloadAllowed: true, ...queued },
        ],
      }),
      chatHistoryItemMedia: async () => ({ items: [asset("standard")] }),
      transferMedia,
      transferChatHistoryItemMedia: (account, _item, request, view) => transferMedia(account, request, view),
      retryJob: async (_account, id) => ({ id, state: "queued" }),
      job: job ?? (async (_account, id) => ({ id, state: "queued" })),
    },
    "a",
    "m",
    interval,
    undefined,
    itemId,
  );
  t.after(() => model.close());
  return { model, asked };
}
const settle = () => new Promise((done) => setTimeout(done, 30));

test("a picture is reported each time it is seen while its copies wait, and as open in the viewer", async (t) => {
  const { model, asked } = queuedPicture(t);
  await model.load();
  const [standard, thumbnail] = model.snapshot().assets;
  let leave = model.show("screen");
  model.ensure(thumbnail);
  model.ensure(standard);
  await settle();
  const both = (view) => [
    ["thumbnail", view],
    ["standard", view],
  ];
  assert.deepEqual(asked.splice(0), both("screen"), "watching a job asks nothing more");
  // Scrolled away and back, or the chat left and opened again.
  leave();
  leave = model.show("screen");
  await settle();
  assert.deepEqual(asked.splice(0), both("screen"));
  const close = model.show("open");
  await settle();
  assert.deepEqual(asked.splice(0), both("open"));
  // The film strip shows the open picture too, which leaves it open.
  const strip = model.show("screen");
  await settle();
  assert.deepEqual(asked.splice(0), both("open"));
  strip();
  close();
  await settle();
  assert.deepEqual(asked.splice(0), [], "closing reports nothing");
  // Opening the same picture again puts it first again.
  model.show("open");
  await settle();
  assert.deepEqual(asked.splice(0), both("open"));
});

test("opening a waiting picture is reported at once, not at the next look at its job", async (t) => {
  const { model, asked } = queuedPicture(t, { interval: 60_000 });
  model.show("screen");
  model.ensure(asset("standard"));
  await settle();
  model.show("open");
  await settle();
  assert.deepEqual(asked, [
    ["standard", "screen"],
    ["standard", "open"],
  ]);
});

test("a reply that arrives after the chat was left reports nothing", async (t) => {
  let answer;
  const { model, asked } = queuedPicture(t, { transfer: () => new Promise((resolve) => (answer = resolve)) });
  const leave = model.show("screen");
  const close = model.show("open");
  model.ensure(asset("standard"));
  close();
  leave();
  answer({ id: "job", state: "queued" });
  await settle();
  assert.deepEqual(asked, [["standard", "open"]]);
});

test("a picture seen again before its first request returns is reported once it does", async (t) => {
  const answers = [];
  const { model, asked } = queuedPicture(t, { transfer: () => new Promise((resolve) => answers.push(resolve)) });
  model.show("screen")();
  // Another chat was opened and left again meanwhile.
  model.show("screen")();
  model.show("screen");
  model.ensure(asset("standard"));
  model.show("open");
  await settle();
  assert.deepEqual(asked, [["standard", "screen"]], "one request at a time");
  answers[0]({ id: "job", state: "queued" });
  await settle();
  assert.deepEqual(asked, [
    ["standard", "screen"],
    ["standard", "open"],
  ]);
});

test("Load and Retry ask for the copy itself, then say who is looking", async (t) => {
  let state = "failed";
  const { model, asked } = queuedPicture(t, { transfer: async () => ({ id: "job", state, retryable: true }) });
  model.show("open");
  model.ensure(asset("standard"));
  await settle();
  assert.deepEqual(asked.splice(0), [["standard", "open"]]);
  state = "queued";
  // The job ended, so Retry reruns it by its ID.
  void model.retrieve({ ...asset("standard"), state: "failed" });
  // The original was never asked for.
  void model.retrieve(asset("original"));
  await settle();
  assert.deepEqual(asked, [
    ["original", undefined],
    ["standard", "open"],
    ["original", "open"],
  ]);
});

test("an opened chat-history picture is reported on its own routes", async (t) => {
  const { model, asked } = queuedPicture(t, { itemId: "4" });
  model.show("open");
  model.ensure(asset("standard"));
  await settle();
  assert.deepEqual(asked, [["standard", "open"]]);
});

test("a full queue is asked again while the picture is open, and when it is next seen", async (t) => {
  let full = true;
  const { model, asked } = queuedPicture(t, {
    transfer: async () => {
      if (full) throw new NativeApiError(503, "media_queue_full", true);
      return { id: "job", state: "queued" };
    },
  });
  await model.load();
  const leave = model.show("screen");
  model.ensure(asset("standard"));
  await settle();
  assert.deepEqual(asked.splice(0), [["standard", "screen"]], "a picture on screen is asked for once");
  leave();
  const close = model.show("open");
  model.ensure(asset("standard"));
  await settle();
  assert.ok(asked.length > 2, "the open picture keeps asking");
  close();
  await settle();
  asked.length = 0;
  await settle();
  assert.deepEqual(asked, [], "closing it stops that");
  full = false;
  model.show("open");
  await settle();
  assert.deepEqual(asked, [["standard", "open"]]);
});

test("an open picture stops asking a full queue once its account is closed", async (t) => {
  const { model, asked } = queuedPicture(t, {
    transfer: async () => {
      throw new NativeApiError(503, "media_queue_full", true);
    },
  });
  model.show("open");
  model.ensure(asset("standard"));
  await settle();
  model.close();
  asked.length = 0;
  await settle();
  assert.deepEqual(asked, []);
});

test("a picture whose progress was lost is asked for again when it is next opened", async (t) => {
  let offline = true;
  const { model, asked } = queuedPicture(t, {
    job: async (_account, id) => {
      if (offline) throw new Error("offline");
      return { id, state: "queued" };
    },
  });
  await model.load();
  model.show("screen");
  model.ensure(asset("standard"));
  await settle();
  offline = false;
  model.show("open");
  await settle();
  assert.deepEqual(asked, [
    ["standard", "screen"],
    ["standard", "open"],
  ]);
});

test("a copy the hub queued by itself is asked for only when someone is looking", async (t) => {
  const { model, asked } = queuedPicture(t);
  const queued = { ...asset("standard"), retryable: false, jobId: "automatic" };
  model.ensure(queued);
  await tick();
  assert.deepEqual(asked, []);
  model.show("open");
  model.ensure(queued);
  await tick();
  assert.deepEqual(asked, [["standard", "open"]]);
});

test("a copy the hub queued, skipped while its picture was out of sight, is reported when that comes back", async (t) => {
  const { model, asked } = queuedPicture(t, { hubQueued: true });
  // Scrolled past before the list of copies arrived.
  model.show("screen")();
  await model.load();
  for (const copy of model.snapshot().assets) model.ensure(copy);
  await settle();
  assert.deepEqual(asked, []);
  model.show("screen");
  await settle();
  assert.deepEqual(asked, [
    ["standard", "screen"],
    ["thumbnail", "screen"],
  ]);
});
