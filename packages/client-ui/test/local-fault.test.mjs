import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { localFaultMessage } from "../src/local-fault.ts";

test("a local problem is explained whether the sign-in failed or never started", () => {
  const files = "Agent WeChat has too many files open. Quit and reopen the app.";
  assert.equal(localFaultMessage("too_many_open_files", true), files);
  assert.equal(localFaultMessage(new NativeApiError(503, "too_many_open_files", true), true), files);
  assert.equal(
    localFaultMessage("local_storage_failed", true),
    "Agent WeChat can't read or write its data on this computer. Check free disk space, then quit and reopen the app.",
  );
});

test("a hub this app doesn't run is named instead of this computer", () => {
  assert.equal(localFaultMessage("too_many_open_files", false), "The hub has too many files open. Restart it, then try again.");
  assert.equal(
    localFaultMessage("local_storage_failed", false),
    "The hub can't read or write its data. Check free disk space on the computer it runs on, then restart the hub.",
  );
});

test("other failures keep their own message", () => {
  for (const cause of ["login_failed", "toString", undefined, null, new NativeApiError(500, "operation_failed", true), new Error("too_many_open_files")])
    for (const appHub of [true, false]) assert.equal(localFaultMessage(cause, appHub), undefined);
});
