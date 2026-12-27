import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { localFaultMessage } from "../src/local-fault.ts";

test("a local problem is explained whether the sign-in failed or never started", () => {
  const files = "Agent WeChat has too many files open. Quit and reopen the app.";
  assert.equal(localFaultMessage("too_many_open_files"), files);
  assert.equal(localFaultMessage(new NativeApiError(503, "too_many_open_files", true)), files);
  assert.equal(
    localFaultMessage("local_storage_failed"),
    "Agent WeChat can't read or write its data on this computer. Check free disk space, then reopen the app.",
  );
});

test("other failures keep their own message", () => {
  for (const cause of ["login_failed", "toString", undefined, null, new NativeApiError(500, "operation_failed", true), new Error("too_many_open_files")])
    assert.equal(localFaultMessage(cause), undefined);
});
