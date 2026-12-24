import assert from "node:assert/strict";
import test from "node:test";
import { refreshGroupAndMembers } from "../src/group-refresh.ts";

/** Refresh against a hub whose group refresh ends with `result`. */
async function refresh(result) {
  const requests = [];
  const start = async (id) => {
    requests.push(id);
    return { id, state: "queued" };
  };
  const client = { refreshGroup: () => start("group"), refreshGroupMembers: () => start("members") };
  const finished = async ({ id }) => ({ id, state: "succeeded", result: id === "group" ? result : { memberCount: 2 } });
  const members = await refreshGroupAndMembers(client, "one", "1@chatroom", finished);
  return { members, requests };
}

test("a hub that reads the members itself gets one request", async () => {
  assert.deepEqual(await refresh({ membersRefreshed: true }), { members: true, requests: ["group"] });
  assert.deepEqual(await refresh({ membersRefreshed: false }), { members: false, requests: ["group"] });
});

test("an older hub is asked for the members separately", async () => {
  assert.deepEqual(await refresh({ recordCount: 2 }), { members: true, requests: ["group", "members"] });
});
