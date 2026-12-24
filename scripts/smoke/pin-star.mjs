// The `wx` commands for pinning an own Moments post and starring a favorite,
// run as the real executable against the simulator.
import assert from "node:assert/strict";

/** `cli` runs `wx --json` with these arguments and returns what it printed. */
export async function checkPinAndStar(cli, waitFor) {
  const posted = await cli("moments", "post", "--text", "Synthetic post to pin", "--idempotency-key", "pin-star-post");
  const id = await waitFor("own post", async () => {
    const operation = await cli("account-operations", "get", posted.id);
    return operation.state === "succeeded" && operation.result.momentId;
  });
  const { author } = await cli("moments", "get", id);
  const listed = async () => (await cli("moments", "list", "--author", author, "--pinned")).items.map((post) => post.id);
  assert.deepEqual(await listed(), []);
  for (const pinned of [true, false]) {
    assert.equal((await cli("moments", pinned ? "pin" : "unpin", id)).pinned, pinned);
    assert.equal((await cli("moments", "get", id)).pinned, pinned);
    assert.deepEqual(await listed(), pinned ? [id] : []);
  }

  await cli("favorites", "add", "--text", "Synthetic favorite to star");
  const favorite = await waitFor("a favorite", async () => (await cli("favorites", "list")).items.find((item) => item.starred === false));
  for (const starred of [true, false]) {
    assert.equal((await cli("favorites", "set", String(favorite.id), "--starred", String(starred))).starred, starred);
    await waitFor(`favorite starred ${starred}`, async () => (await cli("favorites", "get", String(favorite.id))).starred === starred);
  }
}
