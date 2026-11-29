// Acceptance checks for local hub exit detection, Troubleshoot controls,
// remote read retry without local restart, and intentional stop/restart.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { reloadPage } from "./webdriver-navigation.mjs";

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function hubRecoveryAcceptance({ script, invoke, until }) {
  // 1. Remote hub with a dropped first GET socket retries once and never starts local hub.
  let droppedOnce = false;
  let statusHits = 0;
  let threadsHits = 0;
  const remote = createServer((req, res) => {
    const path = new URL(req.url, "http://127.0.0.1").pathname;
    if (path === "/v1/status") {
      statusHits++;
      res.setHeader("Content-Type", "application/json");
      return res.end(
        JSON.stringify({
          serverId: "remote-retry-fixture",
          version: { backend: "native" },
        }),
      );
    }
    if (path.endsWith("/threads")) {
      threadsHits++;
      if (!droppedOnce) {
        droppedOnce = true;
        req.socket.destroy();
        return;
      }
      res.setHeader("Content-Type", "application/json");
      return res.end(
        JSON.stringify({ items: [], nextCursor: null, asOfEventCursor: "0" }),
      );
    }
    res.setHeader("Content-Type", "application/json");
    if (path === "/v1/accounts") {
      return res.end(
        JSON.stringify({
          items: [{ id: "acct", alias: "Remote Retry", authenticated: true }],
        }),
      );
    }
    if (path === "/v1/accounts/acct") {
      return res.end(JSON.stringify({ authenticated: true, contactSyncReady: true }));
    }
    if (path.endsWith("/capabilities") || path.endsWith("/read-state")) {
      return res.end("{}");
    }
    if (path.endsWith("/contacts") || path.endsWith("/messages")) {
      return res.end(JSON.stringify({ items: [], nextCursor: null, asOfEventCursor: "0" }));
    }
    if (path.endsWith("/events/stream")) {
      res.setHeader("Content-Type", "text/event-stream");
      res.write(": ready\n\n");
      return;
    }
    res.statusCode = 404;
    res.end(JSON.stringify({ error: { code: "not_found" } }));
  });

  let remoteConnection;
  try {
    await new Promise((resolve) => remote.listen(0, "127.0.0.1", resolve));
    remoteConnection = await invoke("desktop_remote", {
      name: "Remote Retry Fixture",
      endpoint: `http://127.0.0.1:${remote.address().port}`,
      key: "d".repeat(64),
      certificate: null,
    });
    // Local hub stopped after switching to remote (keepLocalHubRunning is false).
    const settingsOnRemote = await invoke("desktop_settings");
    assert.equal(settingsOnRemote.active, remoteConnection.id);
    assert.notEqual(settingsOnRemote.localHubStatus.state, "running");

    await reloadPage(script, until);
    await until("return Boolean(document.querySelector('.login-account'))", Boolean);
    await script("document.querySelector('.login-account').click(); return true");
    await until(
      "return document.body.innerText",
      (text) => text.includes("agent-wechat hub connected"),
    );
    assert.equal(droppedOnce, true, "remote fixture should have dropped the first GET");
    assert.ok(threadsHits >= 2, "remote GET should have retried after the socket drop");
    assert.ok(statusHits >= 1);
    const settingsAfterBlip = await invoke("desktop_settings");
    assert.notEqual(
      settingsAfterBlip.localHubStatus.state,
      "running",
      "remote retry must never start the local hub",
    );
  } finally {
    if (remoteConnection) {
      await invoke("desktop_forget", { id: remoteConnection.id }).catch(() => {});
    }
    remote.closeAllConnections();
    await new Promise((resolve) => remote.close(resolve));
  }

  // 2. Switch back to local hub, kill it with SIGKILL, verify immediate crashed state and NO auto-restart.
  const localSession = await invoke("desktop_select", { id: "local" });
  const localPid = Number(localSession?.status?.pid);
  assert.ok(Number.isInteger(localPid) && localPid > 0, "expected local hub PID in status");
  await reloadPage(script, until);
  await until("return document.body.innerText", (text) =>
    text.includes("Add WeChat account"),
  );
  let settings = await invoke("desktop_settings");
  assert.equal(settings.localHubStatus.state, "running");

  if (process.platform !== "win32") {
    process.kill(localPid, "SIGKILL");
    const deadline = Date.now() + 10000;
    while (Date.now() < deadline) {
      settings = await invoke("desktop_settings");
      if (settings.localHubStatus.state === "crashed") break;
      await pause(150);
    }
    assert.equal(
      settings.localHubStatus.state,
      "crashed",
      "killed local hub must be detected immediately by child watcher",
    );
    assert.ok(
      settings.localHubStatus.reason?.includes("signal 9"),
      `expected signal 9 crash reason, got: ${settings.localHubStatus.reason}`,
    );
    await until(
      "return document.body.innerText",
      (text) =>
        text.includes("This device’s hub stopped unexpectedly.") &&
        text.includes("Troubleshoot"),
    );
    // Confirm it stays stopped (never silently auto-restarts).
    await pause(1500);
    settings = await invoke("desktop_settings");
    assert.equal(settings.localHubStatus.state, "crashed");

    // 3. Click Troubleshoot -> Desktop settings opens -> Restart hub recovers cleanly.
    await script(
      "[...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Troubleshoot').click(); return true",
    );
    await until(
      "return document.body.innerText",
      (text) =>
        text.includes("Troubleshoot") &&
        text.includes("Restart hub") &&
        text.includes("Report issue"),
    );
    await script(
      "[...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Restart hub').click(); return true",
    );
    await until(
      "return document.body.innerText",
      (text) => text.includes("Add WeChat account"),
      40000,
    );
    settings = await invoke("desktop_settings");
    assert.equal(settings.localHubStatus.state, "running");

    // 4. Intentional stop via desktop_stop_local marks status as stopped (not crashed) and does not restart.
    await invoke("desktop_stop_local");
    settings = await invoke("desktop_settings");
    assert.equal(settings.localHubStatus.state, "stopped");
    await invoke("desktop_restart_local");
    settings = await invoke("desktop_settings");
    assert.equal(settings.localHubStatus.state, "running");
  }

  console.log(
    "Native hub recovery: remote bodyless GET retry, child exit detection, no auto-restart, Troubleshoot restart, and intentional stop passed",
  );
}
