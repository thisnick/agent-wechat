import assert from "node:assert/strict";
import { test } from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { canRetryRedPacket, classifyRedPacketError, formatClaimTime, formatFen, RedPacketViewer } from "../src/red-packet.ts";

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

test("formatFen formats integer cents into yuan text", () => {
  assert.equal(formatFen(0), "¥0.00");
  assert.equal(formatFen(1), "¥0.01");
  assert.equal(formatFen(888), "¥8.88");
  assert.equal(formatFen(12345), "¥123.45");
  assert.equal(formatFen(-50), "-¥0.50");
});

test("classifyRedPacketError maps daemon error codes cleanly", () => {
  assert.equal(classifyRedPacketError(new NativeApiError(409, "red_packet_target_unavailable", false)), "not_eligible");
  assert.equal(classifyRedPacketError(new NativeApiError(502, "red_packet_status_unavailable", true)), "unavailable");
  assert.equal(classifyRedPacketError(new NativeApiError(409, "auth_required", false)), "signed_out");
  assert.equal(classifyRedPacketError(new NativeApiError(409, "media_disconnected", false)), "offline");
  assert.equal(classifyRedPacketError(new NativeApiError(503, "service_stopping", true)), "offline");
  assert.equal(classifyRedPacketError(new Error("boom")), "failed");
  assert.equal(canRetryRedPacket("unavailable"), true);
  assert.equal(canRetryRedPacket("not_eligible"), false);
  assert.equal(canRetryRedPacket("signed_out"), false);
});

test("RedPacketViewer loads cover, opens once, and paginates details", async () => {
  const calls = [];
  const client = {
    async redPacket(_account, _message, query = {}) {
      calls.push({ op: "get", query });
      if (query.offset === 1) {
        return {
          messageId: "m1",
          kind: "lucky_draw",
          redPacketStatus: "opened",
          canOpen: false,
          canViewDetails: true,
          isSender: false,
          senderName: "Mei Lin",
          wishing: "Team coffee!",
          detail: {
            amountCents: 666,
            receivedCount: 2,
            receivedAmountCents: 1000,
            totalCount: 3,
            totalAmountCents: 1000,
            headTitle: "2/3 opened",
            records: [{ recipientName: "Daniel Park", amountCents: 334, receivedAtText: "1733549900" }],
          },
        };
      }
      return {
        messageId: "m1",
        kind: "lucky_draw",
        redPacketStatus: "unopened",
        canOpen: true,
        canViewDetails: true,
        isSender: false,
        senderName: "Mei Lin",
        wishing: "Team coffee!",
      };
    },
    async openRedPacket() {
      calls.push({ op: "open" });
      return {
        messageId: "m1",
        outcome: "done",
        sent: true,
        kind: "lucky_draw",
        redPacketStatus: "opened",
        senderName: "Mei Lin",
        wishing: "Team coffee!",
        systemMessage: "You opened Mei Lin's Red Packet",
        detail: {
          amountCents: 666,
          receivedCount: 2,
          receivedAmountCents: 1000,
          totalCount: 3,
          totalAmountCents: 1000,
          headTitle: "2/3 opened",
          changeWording: "Deposited to Balance",
          records: [{ recipientName: "You", amountCents: 666, receivedAtText: "1733550000", gameTips: "Luckiest draw" }],
          nextOffset: 1,
          beforeTimestamp: "1733550000",
        },
      };
    },
  };

  const viewer = new RedPacketViewer(client, { accountId: "acct", messageId: "m1" });
  viewer.load();
  await flush();
  let snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.view.canOpen, true);
  assert.equal(snap.view.detail, undefined);

  viewer.open();
  await flush();
  snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.view.canOpen, false);
  assert.equal(snap.view.detail?.amountCents, 666);
  assert.equal(snap.view.detail?.records.length, 1);

  // Calling open again is ignored once settled.
  viewer.open();
  await flush();
  assert.equal(calls.filter((c) => c.op === "open").length, 1);

  viewer.loadMore();
  await flush();
  snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.view.detail?.records.length, 2);
  assert.equal(snap.view.detail?.records[1].recipientName, "Daniel Park");
  assert.equal(snap.view.detail?.nextOffset, undefined);
  viewer.close();
});

test("formatClaimTime formats Unix seconds and leaves formatted text untouched", () => {
  assert.equal(formatClaimTime(""), "");
  assert.equal(formatClaimTime("12:00"), "12:00");
  assert.match(formatClaimTime("1700000500"), /\d{1,2}:\d{2}/);
  assert.notEqual(formatClaimTime("1700000500"), "1700000500");
});

test("RedPacketViewer keeps refusal and unknown outcomes without retrying POST", async () => {
  let opens = 0;
  let gets = 0;
  const client = {
    async redPacket() {
      gets += 1;
      return {
        messageId: "m2",
        kind: "direct",
        redPacketStatus: "unopened",
        canOpen: true,
        canViewDetails: false,
        isSender: false,
        senderName: "Mei Lin",
        wishing: "Best wishes!",
      };
    },
    async openRedPacket() {
      opens += 1;
      return {
        messageId: "m2",
        outcome: "unknown",
        sent: true,
      };
    },
  };

  const viewer = new RedPacketViewer(client, { accountId: "acct", messageId: "m2" });
  viewer.load();
  await flush();
  viewer.open();
  await flush();
  const snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.openResult?.outcome, "unknown");
  assert.equal(snap.view.canOpen, false);
  assert.equal(opens, 1);

  // Refreshing calls GET only, never POST.
  viewer.load();
  await flush();
  assert.equal(gets, 2);
  assert.equal(opens, 1);
  viewer.close();
});

test("RedPacketViewer prevents stale loadDetail from overwriting open() and preserves page-1 metadata on loadMore()", async () => {
  let resolveDetail;
  const client = {
    async redPacket(_account, _message, query = {}) {
      if (query.offset === 1) {
        // Simulate a partial paginated qrydetailwxhb reply that omits base status/kind/counts.
        return {
          messageId: "m3",
          kind: "direct",
          redPacketStatus: "unknown",
          canOpen: false,
          canViewDetails: false,
          isSender: false,
          detail: {
            amountCents: 0,
            receivedCount: 0,
            receivedAmountCents: 0,
            totalCount: 0,
            totalAmountCents: 0,
            records: [{ recipientName: "Daniel Park", amountCents: 334, receivedAtText: "1700000500" }],
          },
        };
      }
      if (query.detail) {
        return await new Promise((resolve) => {
          resolveDetail = resolve;
        });
      }
      return {
        messageId: "m3",
        kind: "lucky_draw",
        redPacketStatus: "unopened",
        canOpen: true,
        canViewDetails: true,
        isSender: false,
        senderName: "Mei Chen",
        wishing: "Team coffee!",
      };
    },
    async openRedPacket() {
      return {
        messageId: "m3",
        outcome: "done",
        sent: true,
        kind: "lucky_draw",
        redPacketStatus: "opened",
        senderName: "Mei Chen",
        wishing: "Team coffee!",
        detail: {
          amountCents: 666,
          receivedCount: 2,
          receivedAmountCents: 1000,
          totalCount: 3,
          totalAmountCents: 1000,
          headTitle: "2/3 opened",
          records: [{ recipientName: "You", amountCents: 666, receivedAtText: "1700000600" }],
          nextOffset: 1,
          beforeTimestamp: "1700000600",
        },
      };
    },
  };

  const viewer = new RedPacketViewer(client, { accountId: "acct", messageId: "m3" });
  viewer.load();
  await flush();
  viewer.loadDetail();
  viewer.open();
  await flush();
  // Resolve the superseded pre-open detail request AFTER open() finished.
  resolveDetail({
    messageId: "m3",
    kind: "lucky_draw",
    redPacketStatus: "unopened",
    canOpen: false,
    canViewDetails: true,
    isSender: false,
    detail: { amountCents: 0, receivedCount: 1, receivedAmountCents: 334, totalCount: 3, totalAmountCents: 1000, records: [] },
  });
  await flush();
  let snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.view.redPacketStatus, "opened");
  assert.equal(snap.view.detail?.amountCents, 666);

  // Page 2 with partial metadata keeps page-1 kind, status, totals, and appends records.
  viewer.loadMore();
  await flush();
  snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.view.kind, "lucky_draw");
  assert.equal(snap.view.redPacketStatus, "opened");
  assert.equal(snap.view.detail?.receivedCount, 2);
  assert.equal(snap.view.detail?.totalCount, 3);
  assert.equal(snap.view.detail?.records.length, 2);
  viewer.close();
});

test("RedPacketViewer keeps canOpen when viewing unopened group details, supports showCover, and turns client open errors into unknown", async () => {
  let openMode = "network_error";
  const client = {
    async redPacket(_account, _message, query = {}) {
      if (query.detail) {
        return {
          messageId: "m4",
          kind: "lucky_draw",
          redPacketStatus: "unopened",
          canOpen: false,
          canViewDetails: true,
          isSender: false,
          senderName: "Mei Chen",
          wishing: "Team coffee!",
          detail: {
            amountCents: 0,
            receivedCount: 1,
            receivedAmountCents: 334,
            totalCount: 3,
            totalAmountCents: 1000,
            records: [{ recipientName: "Daniel Park", amountCents: 334, receivedAtText: "1700000500" }],
          },
        };
      }
      return {
        messageId: "m4",
        kind: "lucky_draw",
        redPacketStatus: "unopened",
        canOpen: true,
        canViewDetails: true,
        isSender: false,
        senderName: "Mei Chen",
        wishing: "Team coffee!",
      };
    },
    async openRedPacket() {
      if (openMode === "network_error") throw new TypeError("Failed to fetch");
      throw new NativeApiError(409, "auth_required", false);
    },
  };

  const viewer = new RedPacketViewer(client, { accountId: "acct", messageId: "m4" });
  viewer.load();
  await flush();
  viewer.loadDetail();
  await flush();
  let snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.viewingDetail, true);
  assert.equal(snap.view.canOpen, true);

  viewer.showCover();
  snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.viewingDetail, false);
  assert.equal(snap.view.canOpen, true);

  // Client-side network/timeout drop during POST /open must report unknown and hide Open.
  viewer.open();
  await flush();
  snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.viewingDetail, false);
  assert.equal(snap.view.canOpen, false);
  assert.equal(snap.openResult?.outcome, "unknown");
  assert.equal(snap.openResult?.sent, true);
  assert.equal(snap.actionError, undefined);

  // Refresh restores cover; definitive pre-send daemon refusal reports actionError cleanly.
  openMode = "auth_required";
  viewer.load();
  await flush();
  viewer.open();
  await flush();
  snap = viewer.snapshot();
  assert.equal(snap.status, "ready");
  assert.equal(snap.actionError, "signed_out");
  assert.equal(snap.openResult, undefined);
  viewer.close();
});
