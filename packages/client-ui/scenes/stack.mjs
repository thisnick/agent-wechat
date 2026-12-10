// A disposable synthetic hub for one scene: the wx-dev simulator upstream plus a
// real hub on a fresh data directory, as scripts/dev.mjs runs them, but without
// the clock ticking. The simulator clock only moves when a scene advances it.
//
// Owns exactly the two child processes it starts and stops only those.
import { spawn } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createInterface } from "node:readline";

const packageDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const repositoryDir = resolve(packageDir, "../..");

/** The wx-dev binary: WX_DEV_BINARY, else the `--profile test` build of the simulator. */
export function simulatorBinary() {
  if (process.env.WX_DEV_BINARY) return resolve(process.env.WX_DEV_BINARY);
  const target = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(repositoryDir, "packages/native-client-rust/target");
  return join(target, "debug", process.platform === "win32" ? "wx-dev.exe" : "wx-dev");
}

function launch(binary, command, dataDir, args = []) {
  const child = spawn(binary, [command, "--data-dir", dataDir, ...args], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  child.stderr.resume();
  const ready = new Promise((done, reject) => {
    const lines = createInterface({ input: child.stdout });
    const timer = setTimeout(() => reject(new Error(`wx-dev ${command} did not start in 30 s`)), 30_000);
    child.once("error", reject);
    child.once("exit", () => {
      clearTimeout(timer);
      reject(new Error(`wx-dev ${command} stopped before it was ready`));
    });
    lines.once("line", (line) => {
      clearTimeout(timer);
      try {
        const info = JSON.parse(line);
        if (info.state !== "ready") throw new Error("not ready");
        done(info);
      } catch {
        reject(new Error(`wx-dev ${command} printed an unexpected startup line`));
      }
    });
  });
  return { child, ready };
}

async function post(url, token, body, timeout = 5000) {
  return fetch(url, {
    method: "POST",
    redirect: "error",
    signal: AbortSignal.timeout(timeout),
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
}

/** Waits up to `timeout` ms for a child to exit by itself; resolves to whether it did. */
async function exited(child, timeout) {
  if (child.exitCode !== null || child.signalCode !== null) return true;
  return new Promise((done) => {
    const timer = setTimeout(() => done(false), timeout);
    child.once("exit", () => {
      clearTimeout(timer);
      done(true);
    });
  });
}

/** Starts the simulator, then a hub that uses it, on `dataDir`. Returns what talks to them. */
async function launchBoth(binary, dataDir) {
  const children = [];
  const running = { children, upstream: null, hub: null, controlToken: null };
  try {
    const first = launch(binary, "upstream", dataDir);
    children.push(first.child);
    const upstream = await first.ready;
    running.controlToken = (await readFile(upstream.controlTokenFile, "utf8")).trim();
    running.upstream = `http://${upstream.upstream}`;
    const second = launch(binary, "hub", dataDir, ["--upstream", upstream.upstream]);
    children.push(second.child);
    const hub = await second.ready;
    const token = (await readFile(hub.tokenFile, "utf8")).trim();
    const status = await (await fetch(`${hub.endpoint}/v1/status`, { headers: { Authorization: `Bearer ${token}` } })).json();
    if (status.version?.backend !== "simulator") throw new Error("Scenes need a simulator hub");
    running.hub = { endpoint: hub.endpoint, token, serverId: status.serverId };
    return running;
  } catch (error) {
    await kill(running);
    throw error;
  }
}

/** Kills both processes and waits for them: for a stack whose data directory is about to be removed. */
async function kill({ children }) {
  await Promise.all(
    children.map(async (child) => {
      if (child.exitCode !== null || child.signalCode !== null) return;
      const exit = new Promise((done) => child.once("exit", done));
      child.kill("SIGKILL");
      await exit;
    }),
  );
}

/**
 * Asks the hub, then the simulator, to stop, and waits for both processes, so that their
 * data is complete. Throws, after killing them, when one doesn't stop in time.
 */
async function shutDown(running) {
  const { children, upstream, hub, controlToken } = running;
  if (hub) {
    try {
      const status = await (
        await fetch(`${hub.endpoint}/v1/status`, {
          headers: { Authorization: `Bearer ${hub.token}` },
          signal: AbortSignal.timeout(3000),
        })
      ).json();
      await post(`${hub.endpoint}/v1/daemon/shutdown`, hub.token, status, 3000);
    } catch {
      /* The owned child is stopped below. */
    }
  }
  if (upstream && controlToken) await post(`${upstream}/shutdown`, controlToken, {}, 3000).catch(() => {});
  const stopped = await Promise.all(children.map((child) => exited(child, 10_000)));
  if (stopped.every(Boolean)) return;
  await kill(running);
  throw new Error("The scene's hub or simulator did not stop within 10 s, so its data may be incomplete");
}

/**
 * Starts a simulator and hub on a fresh data directory: `dataDir`, which must not
 * exist yet, or a new temporary one. `control(op)` drives the simulator (ops in
 * crates/wechat-simulator/src/contract.rs `Control`); `stop()` shuts both down and
 * removes the data directory.
 *
 * `save(dir)` stops both and copies the data directory to `dir`; `restore(dir)`
 * replaces the data directory with a copy of `dir` and starts both again, as a hub
 * restarts on its existing data. The hub only accepts profiles inside the data
 * directory it registered them in, so a copy restores only at the path it was saved from.
 */
export async function startStack({ binary = simulatorBinary(), dataDir } = {}) {
  if (dataDir) await mkdir(dataDir, { recursive: false, mode: 0o700 });
  else dataDir = await mkdtemp(join(tmpdir(), "agentwechat-scenes-"));
  let running = null;
  const start = async () => {
    running = await launchBoth(binary, dataDir);
  };
  /** Stops both processes: cleanly when their data is kept, at once when it is about to be removed. */
  const halt = async ({ keep }) => {
    const stopping = running;
    running = null;
    if (stopping) await (keep ? shutDown(stopping) : kill(stopping));
  };
  const current = () => {
    if (!running) throw new Error("The scene's simulator and hub are not running");
    return running;
  };
  try {
    await start();
  } catch (error) {
    await rm(dataDir, { recursive: true, force: true });
    throw error;
  }
  return {
    dataDir,
    /** The running hub's `endpoint`, `token` and `serverId`; the endpoint changes when the stack restarts. */
    get hub() {
      return current().hub;
    },
    /** The simulator's address. */
    get upstream() {
      return current().upstream;
    },
    async control(body) {
      const { upstream, controlToken } = current();
      const response = await post(`${upstream}/control`, controlToken, body);
      if (!response.ok) throw new Error(`Simulator control ${JSON.stringify(body.op)} failed (${response.status})`);
      return response.json().catch(() => undefined);
    },
    async clock() {
      const { upstream, controlToken } = current();
      const response = await fetch(`${upstream}/state`, {
        headers: { Authorization: `Bearer ${controlToken}` },
        signal: AbortSignal.timeout(5000),
      });
      if (!response.ok) throw new Error("Simulator state unavailable");
      return (await response.json()).clock;
    },
    async save(dir) {
      await halt({ keep: true });
      await cp(dataDir, dir, { recursive: true, errorOnExist: true, force: false });
    },
    async restore(dir) {
      await halt({ keep: false });
      await rm(dataDir, { recursive: true, force: true });
      await cp(dir, dataDir, { recursive: true });
      await start();
    },
    async stop() {
      try {
        await halt({ keep: false });
      } finally {
        await rm(dataDir, { recursive: true, force: true });
      }
    },
  };
}
