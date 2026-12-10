import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { GroupMutations, isThreadPreferenceAction, resolveGroupSettingsLaunch, validGroupReceipt } from "../src/group-creation.ts";
import {
  announcementCharCount,
  formatGroupQrExpiry,
  GROUP_QR_VALID_MS,
  groupQrExpiresAt,
  groupQrExtension,
  groupQrFilename,
  groupSettingOutcomeError,
  MAX_GROUP_ANNOUNCEMENT_CHARS,
  MAX_GROUP_REMARK_BYTES,
  normalizeGroupAnnouncement,
  normalizeGroupRemark,
  readableGroupQrError,
  validateGroupAnnouncement,
  validateGroupRemark,
  waitGroupSettingOperation,
} from "../src/group-extras-helpers.ts";

test("group remark validation trims outer whitespace, allows empty to clear, and enforces 256 UTF-8 bytes", () => {
  assert.equal(normalizeGroupRemark("  Bay Area Hikes  "), "Bay Area Hikes");
  assert.equal(normalizeGroupRemark("   "), "");

  const blank = validateGroupRemark("   ");
  assert.equal(blank.valid, true);
  assert.equal(blank.normalized, "");
  assert.equal(blank.bytes, 0);

  // 85 CJK characters = 255 UTF-8 bytes (valid); 86 CJK characters = 258 UTF-8 bytes (too long).
  const okCjk = validateGroupRemark("群".repeat(85));
  assert.equal(okCjk.valid, true);
  assert.equal(okCjk.bytes, 255);

  const overCjk = validateGroupRemark("群".repeat(86));
  assert.equal(overCjk.valid, false);
  assert.equal(overCjk.reason, "too_long");
  assert.equal(overCjk.bytes, 258);

  const exactAscii = validateGroupRemark("a".repeat(MAX_GROUP_REMARK_BYTES));
  assert.equal(exactAscii.valid, true);
  assert.equal(exactAscii.bytes, MAX_GROUP_REMARK_BYTES);

  const control = validateGroupRemark("Bad\nremark");
  assert.equal(control.valid, false);
  assert.equal(control.reason, "control_chars");
});

test("group announcement validation normalizes CRLF, counts Unicode scalar characters, and enforces 2,000-char cap", () => {
  assert.equal(normalizeGroupAnnouncement("  \r\nLine 1\r\nLine 2  \n"), "Line 1\nLine 2");

  // Emoji surrogate pair counts as 1 Unicode scalar character (matching Rust chars().count()).
  const emoji = "🏔";
  assert.equal(emoji.length, 2);
  assert.equal(announcementCharCount(emoji), 1);

  const empty = validateGroupAnnouncement(" \r\n ");
  assert.equal(empty.valid, false);
  assert.equal(empty.reason, "empty");

  const atLimit = validateGroupAnnouncement(emoji.repeat(MAX_GROUP_ANNOUNCEMENT_CHARS));
  assert.equal(atLimit.valid, true);
  assert.equal(atLimit.chars, MAX_GROUP_ANNOUNCEMENT_CHARS);

  const overLimit = validateGroupAnnouncement(emoji.repeat(MAX_GROUP_ANNOUNCEMENT_CHARS + 1));
  assert.equal(overLimit.valid, false);
  assert.equal(overLimit.reason, "too_long");
  assert.equal(overLimit.chars, MAX_GROUP_ANNOUNCEMENT_CHARS + 1);

  const withInternalNewline = validateGroupAnnouncement("First line\nSecond line");
  assert.equal(withInternalNewline.valid, true);

  const withNull = validateGroupAnnouncement("First\u0000line");
  assert.equal(withNull.valid, false);
  assert.equal(withNull.reason, "control_chars");
});

test("group QR expiry, filename sanitization, and error mapping handle edge cases", () => {
  const fetched = Date.UTC(2026, 11, 9, 12, 0, 0);
  assert.equal(groupQrExpiresAt(fetched), fetched + GROUP_QR_VALID_MS);
  const expectedDate = new Date(fetched + GROUP_QR_VALID_MS).toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
  assert.equal(formatGroupQrExpiry(fetched, "en-US"), expectedDate);

  assert.equal(groupQrExtension("image/png"), "png");
  assert.equal(groupQrExtension("image/jpeg; charset=binary"), "jpg");
  assert.equal(groupQrExtension("image/gif"), "gif");

  assert.equal(groupQrFilename("Weekend Trail Crew", "image/png"), "Weekend-Trail-Crew-qr.png");
  assert.equal(groupQrFilename("../bad:name*?", "image/jpeg"), "..-bad-name-qr.jpg");
  assert.equal(groupQrFilename("   ///   ", "image/png"), "group-qr.png");

  assert.match(readableGroupQrError(new NativeApiError(502, "group_qr_code_unavailable")), /didn’t return a QR code/i);
  assert.match(readableGroupQrError(new NativeApiError(409, "ordinary_group_required")), /member|Refresh/i);
  assert.match(readableGroupQrError(new NativeApiError(403, "forbidden")), /access key/i);
});

test("waitGroupSettingOperation polls until terminal and maps retryable vs rejected outcomes", async () => {
  const states = ["queued", "running", "succeeded"];
  let reads = 0;
  const settled = await waitGroupSettingOperation(
    {
      operation: async (account, id) => {
        assert.equal(account, "a");
        assert.equal(id, "op-1");
        reads++;
        return { id, accountId: account, kind: "group_mutation", state: states[reads], result: {}, createdAt: "", updatedAt: "" };
      },
    },
    "a",
    { id: "op-1", accountId: "a", kind: "group_mutation", state: "queued", result: {}, createdAt: "", updatedAt: "" },
    new AbortController().signal,
    { pollMs: 1, timeoutMs: 2000 },
  );
  assert.equal(settled.state, "succeeded");
  assert.equal(reads, 2);
  assert.equal(groupSettingOutcomeError(settled, "remark"), null);

  const retryable = { ...settled, state: "failed", result: { retryable: true } };
  assert.match(groupSettingOutcomeError(retryable, "remark"), /confirm/i);
  assert.match(groupSettingOutcomeError(retryable, "save_to_contacts"), /confirm/i);

  const rejected = { ...settled, state: "failed", result: { retryable: false } };
  assert.match(groupSettingOutcomeError(rejected, "remark"), /remark/i);
  assert.match(groupSettingOutcomeError(rejected, "save_to_contacts"), /Save to contacts/i);
});

test("GroupMutations persists an idempotency key for set_announcement and recovers a lost reply with the same key", async (t) => {
  assert.equal(validGroupReceipt({ key: "k", input: { action: "set_announcement", groupId: "room@chatroom", text: "Hi all" } }, "room@chatroom"), true);
  assert.equal(validGroupReceipt({ key: "k", input: { action: "set_announcement", groupId: "room@chatroom" } }, "room@chatroom"), false);

  const seen = [];
  let saved = null;
  const storage = {
    read: () => saved,
    write: (value) => {
      saved = value;
    },
  };
  const model = new GroupMutations(
    {
      publishGroupAnnouncement: async (account, groupId, text, key) => {
        seen.push({ account, groupId, text, key });
        if (seen.length === 1) throw new Error("lost reply");
        return {
          id: "announce-op",
          accountId: account,
          kind: "group_mutation",
          state: "succeeded",
          result: { action: "set_announcement", targetId: groupId, remoteOutcome: "accepted", profileProjection: "complete" },
        };
      },
    },
    "a",
    storage,
  );
  t.after(() => model.close());

  await model.run({ action: "set_announcement", groupId: "room@chatroom", text: "Saturday hike at 8am" });
  const key = saved.key;
  assert.ok(key);
  assert.equal(model.snapshot().receipt.operation, undefined);

  await model.check();
  assert.equal(seen.length, 2);
  assert.equal(seen[0].key, key);
  assert.equal(seen[1].key, key);
  assert.equal(model.snapshot().receipt.operation.state, "succeeded");
});

test("settled fold receipts in shared GroupMutations do not hijack Group Settings actions", async (t) => {
  assert.equal(isThreadPreferenceAction("pin"), true);
  assert.equal(isThreadPreferenceAction("mute"), true);
  assert.equal(isThreadPreferenceAction("fold"), true);
  assert.equal(isThreadPreferenceAction("rename"), false);
  assert.equal(isThreadPreferenceAction("set_announcement"), false);

  let saved = null;
  const storage = {
    read: () => saved,
    write: (value) => {
      saved = value;
    },
  };
  const nextFoldOp = {
    id: "fold-op-1",
    accountId: "a",
    kind: "group_mutation",
    state: "succeeded",
    result: { action: "fold", targetId: "room@chatroom", folded: true, remoteOutcome: "accepted", profileProjection: "complete" },
  };
  const model = new GroupMutations(
    {
      setThreadFolded: async () => nextFoldOp,
      operation: async () => nextFoldOp,
    },
    "a",
    storage,
  );
  t.after(() => model.close());

  // Fold the group: the settled fold receipt stays in GroupMutations and storage.
  await model.run({ action: "fold", groupId: "room@chatroom", folded: true });
  assert.equal(model.snapshot().receipt?.input.action, "fold");
  assert.equal(saved?.input.action, "fold");

  // Every group settings action clears the settled fold receipt and opens the action directly,
  // instead of falling through to the fold's "Group change result" dialog.
  for (const action of ["rename", "leave", "add_members", "remove_members", "my_name", "set_announcement", "clear_announcement"]) {
    assert.equal(resolveGroupSettingsLaunch(model.snapshot().receipt, action), "clear_and_open", `${action} must clear settled fold receipt`);
  }

  // Pending or needs_review fold receipts block group settings actions until settled.
  const pendingFold = {
    key: "k-pending",
    input: { action: "fold", groupId: "room@chatroom", folded: false },
    operation: { ...nextFoldOp, state: "running" },
  };
  const reviewFold = {
    key: "k-review",
    input: { action: "fold", groupId: "room@chatroom", folded: false },
    operation: { ...nextFoldOp, state: "needs_review" },
  };
  assert.equal(resolveGroupSettingsLaunch(pendingFold, "rename"), "blocked");
  assert.equal(resolveGroupSettingsLaunch(reviewFold, "set_announcement"), "blocked");

  // Non-preference group receipts still open the result view for other actions.
  const renameReceipt = {
    key: "k-rename",
    input: { action: "rename", groupId: "room@chatroom", name: "New name" },
    operation: { ...nextFoldOp, result: { action: "rename", targetId: "room@chatroom", remoteOutcome: "accepted", profileProjection: "complete" } },
  };
  assert.equal(resolveGroupSettingsLaunch(renameReceipt, "leave"), "show_result");
  assert.equal(resolveGroupSettingsLaunch(renameReceipt, "set_announcement"), "show_result");
});
