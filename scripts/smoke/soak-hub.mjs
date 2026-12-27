// One hub of a soak script, on its own data folder, with one account.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { readFile } from "node:fs/promises";
import { promisify } from "node:util";
import { NativeWeChatClient } from "../../packages/shared/src/native-client.ts";
import { readCounts } from "./soak-counts.mjs";
import { waitFor } from "./soak-harness.mjs";

const execute = promisify(execFile);
const ENDED = ["succeeded", "failed", "expired", "rejected"];

export class Hub {
  /** `processes` starts it, on the data folder that `processes` has. */
  constructor(processes, account) {
    this.processes = processes;
    this.account = account;
  }

  /** Starts the hub against `upstream`, with `env` added to its environment. */
  async start(upstream, env) {
    this.process = await this.processes.start("hub", ["--upstream", upstream, "--print-counts-on-exit"], env);
    this.endpoint = this.process.ready.endpoint;
    this.pid = this.process.child.pid;
    this.token = (await readFile(this.process.ready.tokenFile, "utf8")).trim();
    this.client = new NativeWeChatClient({ baseUrl: this.endpoint, token: this.token, timeoutMs: 60000 });
  }

  /** Asks the hub to shut down and waits until it has. */
  async stop() {
    const { pid, serverId, ownershipGeneration } = await this.client.status();
    await this.client.request("v1/daemon/shutdown", { method: "POST", body: JSON.stringify({ pid, serverId, ownershipGeneration }) });
    const { child } = this.process;
    await waitFor("hub shutdown", () => child.exitCode !== null || child.signalCode !== null);
  }

  /** Runs another `wx-dev` command on the hub's data folder and reads its JSON. */
  async wxDev(command, ...args) {
    const { binary, data } = this.processes;
    const { stdout } = await execute(binary, [command, "--data-dir", data, ...args], { timeout: 300000, maxBuffer: 16 << 20 });
    return JSON.parse(stdout);
  }

  /** What the hub has counted since it started. */
  counts() {
    return readCounts(this.endpoint, this.token);
  }

  /** Waits until messages arrive by push. */
  async connected() {
    await waitFor("push connected", async () => (await this.client.account(this.account)).incomingTransport === "simulator_push", 120000);
  }

  /** The work still queued, by kind. */
  async queued() {
    return (await this.wxDev("queued"))[this.account];
  }

  /** Waits until no work is queued. */
  async idle() {
    let work;
    try {
      await waitFor(
        "queued work to finish",
        async () => {
          work = await this.queued();
          return Object.keys(work).length === 0;
        },
        120000,
      );
    } catch (error) {
      throw new Error(`the hub still had work queued: ${JSON.stringify(work)}`, { cause: error });
    }
  }

  /**
   * Signs in by QR code and gives the state it ended in. `interrupt` runs just
   * before and just after the simulator approves the code.
   */
  async login(upstream, key, interrupt = async () => {}) {
    const { client, account } = this;
    const operation = await client.login(account, { strategy: "qr", qrRefresh: { mode: "manual", maxRefreshes: 0 } }, key);
    const state = async () => (await client.operation(account, operation.id)).state;
    let current;
    await waitFor("QR ready", async () => {
      current = await state();
      return current === "awaiting_scan" || ENDED.includes(current);
    });
    if (current !== "awaiting_scan") return current;
    await interrupt();
    await upstream.control({ op: "login", account, status: "approved" });
    await interrupt();
    await waitFor(
      "sign-in to end",
      async () => {
        current = await state();
        return ENDED.includes(current);
      },
      120000,
    );
    return current;
  }

  /** Creates the account and signs it in. */
  async signIn(upstream) {
    await this.client.createAccount(this.account);
    assert.equal(await this.login(upstream, "login-1"), "succeeded");
    await this.connected();
  }

  /** Every server ID of a chat, oldest first. */
  async serverIds(chat) {
    const ids = [];
    let cursor;
    do {
      const page = await this.client.messages(this.account, chat, { limit: 200, cursor });
      ids.push(...page.items.map((message) => message.serverId));
      cursor = page.nextCursor;
    } while (cursor);
    return ids.reverse();
  }

  /** Checks that a chat has `expected` messages once each, in that order. */
  async checkMessages(chat, expected, when) {
    const wanted = new Set(expected);
    const found = (await this.serverIds(chat)).filter((id) => wanted.has(id));
    assert.deepEqual(found, expected, `messages of ${chat} ${when}`);
  }
}
