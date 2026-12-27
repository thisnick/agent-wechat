import assert from "node:assert/strict";
import { mkdtemp, open, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { bounds, countsOf, filesFindings, kindOf, openFiles } from "./soak-files.mjs";

const storage = "/data/hub/accounts/personal/profile/db_storage";

test("an open file's kind comes from its path", () => {
  assert.equal(kindOf("socket:[12345]"), "sockets");
  assert.equal(kindOf(`${storage}/contact/contact.db`), "profile databases");
  assert.equal(kindOf(`${storage}/message/message_0.db-wal`), "profile journals (-wal)");
  assert.equal(kindOf(`${storage}/message/message_0.db-shm`), "profile journal indexes (-shm)");
  assert.equal(kindOf("/data/hub/registry.sqlite"), "the hub's own stores");
  assert.equal(kindOf("/data/hub/accounts/personal/agent/control.sqlite-wal (deleted)"), "the hub's own stores");
  assert.equal(kindOf("anon_inode:[eventpoll]"), "other files");
});

test("the readers of an account may each hold every database twice, and no more", () => {
  const allowed = bounds(2, 4);
  // Four readers with two connections each, the account's own and a writer.
  const paths = (each) => ["contact/contact.db", "message/message_0.db"].flatMap((name) => Array(each).fill(`${storage}/${name}`));
  assert.deepEqual(filesFindings({ "profile databases": paths(10) }, allowed), []);
  const [finding, ...others] = filesFindings({ "profile databases": [...paths(10), `${storage}/message/message_0.db`] }, allowed);
  assert.equal(finding, "21 profile databases open, more than 20: message/message_0.db ×11, contact/contact.db ×10");
  assert.deepEqual(others, []);
  assert.deepEqual(filesFindings({ pipes: ["pipe:[1]"] }, allowed), ["1 pipes open, more than 0: pipe:[1] ×1"]);
});

test("a leaked file shows in the count", { skip: process.platform !== "linux" }, async () => {
  const folder = await mkdtemp(join(tmpdir(), "soak-files-"));
  const databases = async () => countsOf(await openFiles(process.pid))["the hub's own stores"] ?? 0;
  const before = await databases();
  const leaked = await open(join(folder, "control.sqlite"), "w");
  try {
    assert.equal(await databases(), before + 1);
  } finally {
    await leaked.close();
    await rm(folder, { recursive: true });
  }
});
