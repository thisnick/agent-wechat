import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { NativeApiError } from "@agent-wechat/shared";
import {
  createNativeContactCardTools,
  registerNativeContactCardTools,
} from "./native-contact-card-tool.ts";

const selfArgs = { contactId: "self", idempotencyKey: "logical-card-1" };
const peerArgs = { contactId: "gh_example", idempotencyKey: "logical-card-2" };

function fixture(context: Record<string, unknown> = {}) {
  const cfg: any = {
    channels: {
      "agent-wechat": {
        dmPolicy: "allowlist",
        allowFrom: ["u1"],
        groupPolicy: "allowlist",
        groupAllowFrom: ["u1"],
        native: {
          mode: "external",
          endpoint: "http://127.0.0.1:6174",
          accountId: "a",
          token: "synthetic-native-token-".repeat(3),
          consumerStateDir: "/unused",
        },
      },
    },
  };
  const calls: any[] = [];
  let state = "queued";
  let change: any = {};
  let failure: unknown;
  let hostEffect = () => {};
  const core = { channel: { pairing: { readAllowFromStore: async () => [] } } };
  const client: any = {
    sendContactCard: async (...values: any[]) => {
      calls.push(values);
      if (failure) throw failure;
      return {
        id: "send-card",
        accountId: "a",
        destination: values[1].threadId,
        state,
        serverId: state === "accepted" ? "18446744073709551615" : null,
        localMessageId: state === "accepted" ? "stored-card" : null,
        ...change,
      };
    },
    message: async (_account: string, id: string) => ({
      id,
      accountId: "a",
      threadId: calls.at(-1)[1].threadId,
      direction: "outgoing",
      type: 42,
      serverId: "18446744073709551615",
    }),
  };
  const ctx: any = {
    getRuntimeConfig: () => cfg,
    messageChannel: "agent-wechat",
    nativeChannelId: "room@chatroom",
    requesterSenderId: "u1",
    ...context,
  };
  const tools = createNativeContactCardTools(ctx, {
    core,
    host: async () => {
      hostEffect();
      return { client } as any;
    },
  });
  const run = async (input: any = selfArgs, signal?: AbortSignal) => {
    assert.equal(tools.length, 1);
    return tools[0].execute("tool-call", input, signal);
  };
  return {
    cfg,
    ctx,
    calls,
    tools,
    run,
    state: (value: string) => {
      state = value;
    },
    change: (value: any) => {
      change = value;
    },
    failure: (value: unknown) => {
      failure = value;
    },
    hostEffect: (effect: () => void) => {
      hostEffect = effect;
    },
  };
}

test("contact card tool sends self card in any admitted DM or group chat", async () => {
  for (const nativeChannelId of ["room@chatroom", "u1"]) {
    const f = fixture({ nativeChannelId, senderIsOwner: false });
    const queued: any = await f.run(selfArgs);
    assert.equal(queued.details.state, "queued");
    assert.equal(queued.details.id, "send-card");
    f.state("accepted");
    const accepted: any = await f.run(selfArgs);
    assert.equal(accepted.details.serverId, "18446744073709551615");
    assert.match(accepted.details.note, /rendering is not confirmed/);
    assert.equal(accepted.details.messageId, "stored-card");
    assert.equal(accepted.details.receiptState, "verified");
    assert.equal(f.calls.length, 2);
    assert.deepEqual(f.calls[0], f.calls[1]);
    assert.equal(f.calls[0][0], "a");
    assert.equal(f.calls[0][2], selfArgs.idempotencyKey);
    assert.deepEqual(f.calls[0][1], {
      kind: "contact_card",
      threadId: nativeChannelId,
      contactId: "self",
    });
  }
});

test("contact card tool gates non-self targets to owner invocations with live freshness check", async () => {
  for (const senderIsOwner of [undefined, false, "true", 1]) {
    const f = fixture({ senderIsOwner, assertInvocationCurrent: () => {} });
    await assert.rejects(f.run(peerArgs), /owner authorization/);
    assert.equal(f.calls.length, 0);
  }
  // Even with senderIsOwner: true, missing assertInvocationCurrent must fail closed.
  const withoutFreshness = fixture({ senderIsOwner: true });
  await assert.rejects(withoutFreshness.run(peerArgs), /owner authorization/);
  assert.equal(withoutFreshness.calls.length, 0);

  let freshnessChecks = 0;
  const owner = fixture({
    senderIsOwner: true,
    assertInvocationCurrent: () => {
      freshnessChecks += 1;
    },
  });
  owner.state("accepted");
  const result: any = await owner.run(peerArgs);
  assert.equal(result.details.state, "accepted");
  assert.ok(freshnessChecks >= 1);
  assert.deepEqual(owner.calls[0][1], {
    kind: "contact_card",
    threadId: "room@chatroom",
    contactId: "gh_example",
  });
});

test("contact card tool is hidden without matching channel/account/current-thread facts", () => {
  assert.deepEqual(createNativeContactCardTools({} as any), []);
  for (const value of [
    { messageChannel: "webchat" },
    { nativeChannelId: undefined },
    { requesterSenderId: undefined },
    { agentAccountId: "foreign" },
    { deliveryContext: { channel: "agent-wechat", to: "foreign" } },
    { deliveryContext: { channel: "agent-wechat", to: "room@chatroom", accountId: "foreign" } },
  ]) {
    assert.equal(fixture({ senderIsOwner: true, ...value }).tools.length, 0);
  }
  assert.equal(
    fixture({
      nativeChannelId: undefined,
      deliveryContext: { channel: "agent-wechat", to: "wechat:group:room@chatroom" },
    }).tools.length,
    1,
  );
});

test("contact card arguments cannot change destination or pass invalid contact IDs", async () => {
  const f = fixture({ senderIsOwner: true });
  for (const value of [
    { ...selfArgs, threadId: "elsewhere" },
    { ...selfArgs, accountId: "other" },
    { ...selfArgs, sourceMessageId: "msg-1" },
    { ...selfArgs, idempotencyKey: "" },
    { ...selfArgs, contactId: "" },
    { ...selfArgs, contactId: "bad id" },
    { ...selfArgs, contactId: "room@chatroom" },
    { ...selfArgs, contactId: "worker@openim" },
    { ...selfArgs, contactId: "support@kefu.openim" },
    { ...selfArgs, contactId: "v3_tok@stranger" },
  ]) {
    await assert.rejects(f.run(value));
  }
  assert.equal(f.calls.length, 0);
});

test("sender admission, invocation freshness and account changes are checked before submission", async () => {
  for (const kind of ["policy", "account", "endpoint", "cancel", "invocation", "ownerDrop"]) {
    const f = fixture({ senderIsOwner: true, assertInvocationCurrent: () => {} });
    const abort = new AbortController();
    if (kind === "policy") {
      f.hostEffect(() => {
        f.cfg.channels["agent-wechat"].groupAllowFrom = ["other"];
      });
    }
    if (kind === "account") {
      f.hostEffect(() => {
        f.cfg.channels["agent-wechat"].native.accountId = "other";
      });
    }
    if (kind === "endpoint") {
      f.hostEffect(() => {
        f.cfg.channels["agent-wechat"].native.endpoint = "http://127.0.0.1:6175";
      });
    }
    if (kind === "cancel") abort.abort();
    if (kind === "invocation") {
      f.ctx.assertInvocationCurrent = () => {
        throw Error("stale invocation");
      };
    }
    if (kind === "ownerDrop") {
      f.hostEffect(() => {
        f.ctx.senderIsOwner = false;
      });
    }
    await assert.rejects(f.run(kind === "ownerDrop" ? peerArgs : selfArgs, abort.signal));
    assert.equal(f.calls.length, 0);
  }
});

test("uncertain sends return the original key without retry or claiming success", async () => {
  for (const error of [
    new NativeApiError(503, "transport_unavailable", true),
    Error("synthetic lost response"),
  ]) {
    const f = fixture();
    f.failure(error);
    const result: any = await f.run();
    assert.equal(result.isError, true);
    assert.equal(result.details.state, "submission_unknown");
    assert.equal(result.details.idempotencyKey, selfArgs.idempotencyKey);
    assert.match(result.details.note, /Do not resend/);
    assert.equal(f.calls.length, 1);
  }
  for (const state of ["failed", "needs_review", "cancelled"]) {
    const f = fixture();
    f.state(state);
    const result: any = await f.run();
    assert.equal(result.isError, true);
    assert.equal(result.details.state, state);
    assert.equal(f.calls.length, 1);
  }
  const rejected = fixture();
  rejected.failure(new NativeApiError(409, "idempotency_conflict"));
  await assert.rejects(rejected.run(), /idempotency_conflict/);
  assert.equal(rejected.calls.length, 1);
});

test("foreign receipts fail without another submission and registration matches manifest", async () => {
  for (const change of [{ accountId: "other" }, { destination: "other" }, { id: "" }]) {
    const f = fixture();
    f.change(change);
    await assert.rejects(f.run(), /receipt crosses/);
    assert.equal(f.calls.length, 1);
  }
  const registrations: any[] = [];
  registerNativeContactCardTools({
    registerTool: (...values: any[]) => registrations.push(values),
  } as any);
  assert.equal(registrations[0][0].contextVersion, 2);
  assert.deepEqual(registrations[0][1].names, ["wechat_send_contact_card"]);
  const manifest = JSON.parse(
    readFileSync(new URL("../openclaw.plugin.json", import.meta.url), "utf8"),
  );
  assert.ok(manifest.contracts.tools.includes("wechat_send_contact_card"));
});
