import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import {
  canSelectMessage,
  formatBytes,
  formatDownloadBundleReason,
  formatDownloadKind,
  formatDownloadSizeEstimate,
  formatDownloadSkipReason,
  formatFallbackReason,
  formatOriginalUpgradeNote,
  readableDownloadError,
  readableSaveError,
  waitDownloadBundle,
} from "../src/download-helpers.ts";

test("canSelectMessage admits voice and WeCom cards when download is enabled", () => {
  const voice = {
    type: WECHAT_MESSAGE_TYPE.VOICE,
    appMessageType: null,
    recall: null,
    summary: null,
  };
  const wecom = {
    type: WECHAT_MESSAGE_TYPE.WECOM_CONTACT_CARD,
    appMessageType: null,
    recall: null,
    summary: null,
  };
  const recalled = {
    type: WECHAT_MESSAGE_TYPE.TEXT,
    appMessageType: null,
    recall: { replacementText: "Recalled" },
    summary: null,
  };
  const system = {
    type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN,
    appMessageType: null,
    recall: null,
    summary: null,
  };

  assert.equal(
    canSelectMessage(voice, { forwardEnabled: true, downloadEnabled: false }),
    false,
  );
  assert.equal(
    canSelectMessage(voice, { forwardEnabled: true, downloadEnabled: true }),
    true,
  );
  assert.equal(
    canSelectMessage(wecom, { forwardEnabled: false, downloadEnabled: true }),
    true,
  );
  assert.equal(
    canSelectMessage(recalled, { forwardEnabled: true, downloadEnabled: true }),
    false,
  );
  assert.equal(
    canSelectMessage(system, { forwardEnabled: true, downloadEnabled: true }),
    false,
  );
});

test("formatBytes and formatDownloadSizeEstimate explicitly show Unknown sizes", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1536), "1.50 KB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.00 MB");

  assert.equal(
    formatDownloadSizeEstimate({
      totalItems: 1,
      includedItems: 1,
      skippedItems: 0,
      failedItems: 0,
      fallbackItems: 0,
      cachedBytes: 0,
      fetchBytes: 0,
      unknownSizeCount: 1,
      fetchCount: 1,
    }),
    "Unknown",
  );

  assert.equal(
    formatDownloadSizeEstimate({
      totalItems: 2,
      includedItems: 2,
      skippedItems: 0,
      failedItems: 0,
      fallbackItems: 0,
      cachedBytes: 1024 * 1024,
      fetchBytes: 0,
      unknownSizeCount: 1,
      fetchCount: 1,
    }),
    "~1.00 MB + unknown",
  );

  assert.equal(
    formatOriginalUpgradeNote({
      upgradableCount: 2,
      additionalBytes: 3 * 1024 * 1024,
      unknownSizeCount: 0,
    }),
    "+3.00 MB",
  );
  assert.equal(
    formatOriginalUpgradeNote({
      upgradableCount: 1,
      additionalBytes: 0,
      unknownSizeCount: 0,
    }),
    "",
  );
  assert.equal(
    formatOriginalUpgradeNote({
      upgradableCount: 0,
      additionalBytes: 0,
      unknownSizeCount: 0,
    }),
    "",
  );
  assert.equal(
    formatOriginalUpgradeNote({
      upgradableCount: 1,
      additionalBytes: 0,
      unknownSizeCount: 1,
    }),
    "Extra size unknown",
  );
  assert.equal(
    formatOriginalUpgradeNote({
      upgradableCount: 2,
      additionalBytes: 2 * 1024 * 1024,
      unknownSizeCount: 1,
    }),
    "+2.00 MB + unknown",
  );
  assert.equal(formatDownloadKind("voice"), "Voice note");
  assert.equal(formatDownloadKind("image"), "Image");
  assert.equal(formatDownloadKind("text"), "Message");
  assert.equal(
    formatFallbackReason("standard_unavailable"),
    "Standard copy unavailable",
  );
  assert.equal(formatDownloadSkipReason("unsupported_media"), "Unsupported message");
  assert.equal(
    formatDownloadSkipReason("media_integrity_failed"),
    "File verification failed",
  );
  assert.equal(
    formatDownloadBundleReason("no_downloadable_items"),
    "None of the selected messages can be downloaded.",
  );
  assert.equal(
    readableDownloadError(new NativeApiError(409, "message_recalled", false)),
    "One or more selected messages were recalled and cannot be downloaded.",
  );
  assert.equal(
    readableDownloadError(new NativeApiError(403, "forbidden", false)),
    "Your access key does not allow downloading media attachments.",
  );
  assert.equal(
    readableSaveError("desktop io error"),
    "Could not save the download to disk.",
  );
  assert.equal(
    readableSaveError(new Error("raw internal error")),
    "Could not save the download to disk.",
  );
});

test("waitDownloadBundle polls until ready and stops on abort", async () => {
  const states = ["preparing", "preparing", "ready"];
  let calls = 0;
  const updates = [];
  const client = {
    async messageDownload(_account, id) {
      calls += 1;
      const state = states[Math.min(calls, states.length - 1)];
      return { id, state };
    },
  };
  const settled = await waitDownloadBundle(
    client,
    "acct",
    { id: "dl_1", state: "preparing" },
    {
      pause: async () => {},
      onUpdate: (b) => updates.push(b.state),
    },
  );
  assert.equal(settled.state, "ready");
  assert.deepEqual(updates, ["preparing", "preparing", "ready"]);

  const ac = new AbortController();
  ac.abort();
  await assert.rejects(
    () =>
      waitDownloadBundle(
        client,
        "acct",
        { id: "dl_2", state: "preparing" },
        { signal: ac.signal },
      ),
    { name: "AbortError" },
  );
});
