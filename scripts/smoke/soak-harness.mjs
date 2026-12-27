// What the soak scripts share: starting `wx-dev` processes, waiting for a
// condition, and stopping everything at the end.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";

/** A whole number above zero from the environment. */
export function setting(name, fallback) {
  const value = Number(process.env[name] ?? fallback);
  assert.ok(Number.isInteger(value) && value > 0, `${name} must be a positive integer`);
  return value;
}

/** Repeatable random numbers from 0 to 1 for a seed. */
export function mulberry32(state) {
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Repeats `condition` until it gives a value. `timeout` only ends a wait that would never. */
export async function waitFor(label, condition, timeout = 30000) {
  const deadline = Date.now() + timeout;
  let lastError;
  while (Date.now() < deadline) {
    try {
      const value = await condition();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`Timed out: ${label}`, { cause: lastError });
}

/** The `wx-dev` processes of one run, all on one data folder. */
export class Processes {
  #running = new Set();

  constructor(binary, data) {
    this.binary = binary;
    this.data = data;
  }

  /** Starts `wx-dev <command>`, with `env` added to its environment, and resolves once it prints that it is ready. */
  async start(command, args = [], env = {}) {
    const child = spawn(this.binary, [command, "--data-dir", this.data, ...args], {
      stdio: ["ignore", "pipe", "pipe"],
      env: { ...process.env, ...env },
    });
    this.#running.add(child);
    child.once("exit", () => this.#running.delete(child));
    let diagnostics = "";
    child.stderr.on("data", (chunk) => {
      diagnostics = (diagnostics + chunk).slice(-4000);
    });
    let output = "";
    const closed = new Promise((resolve) => child.stdout.once("end", resolve));
    const ready = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`Startup timeout: ${command}`)), 60000);
      child.once("error", (error) => {
        clearTimeout(timer);
        reject(error);
      });
      child.once("exit", (code) => {
        clearTimeout(timer);
        reject(new Error(`${command} exited ${code}: ${diagnostics}`));
      });
      child.stdout.on("data", (chunk) => {
        output += chunk;
        if (output.includes("\n")) {
          clearTimeout(timer);
          try {
            resolve(JSON.parse(output.slice(0, output.indexOf("\n"))));
          } catch (error) {
            reject(error);
          }
        }
      });
    });
    assert.equal(ready.state, "ready");
    // The lines printed after the first, once the process has closed stdout.
    const rest = async () => {
      await closed;
      return output.split("\n").slice(1).filter(Boolean);
    };
    return { child, ready, rest, diagnostics: () => diagnostics };
  }

  /** Ends every process still running, by force after three seconds. */
  async stopAll() {
    const running = [...this.#running];
    for (const child of running) child.kill();
    await Promise.all(
      running.map(
        (child) =>
          new Promise((resolve) => {
            if (child.exitCode !== null || child.signalCode !== null) return resolve();
            child.once("exit", resolve);
            setTimeout(() => {
              child.kill("SIGKILL");
              resolve();
            }, 3000).unref();
          }),
      ),
    );
  }
}

/** The simulator's control interface. */
export class Upstream {
  constructor(address, token) {
    this.address = address;
    this.token = token;
  }

  async control(input) {
    const response = await fetch(`http://${this.address}/control`, {
      method: "POST",
      headers: { Authorization: `Bearer ${this.token}`, "Content-Type": "application/json" },
      body: JSON.stringify(input),
      signal: AbortSignal.timeout(30000),
    });
    assert.equal(response.status, 200, `Control ${input.op}: ${await response.clone().text()}`);
    return response.json();
  }

  async state() {
    const response = await fetch(`http://${this.address}/state`, { headers: { Authorization: `Bearer ${this.token}` } });
    assert.equal(response.status, 200);
    return response.json();
  }

  async shutdown() {
    await fetch(`http://${this.address}/shutdown`, {
      method: "POST",
      headers: { Authorization: `Bearer ${this.token}` },
      signal: AbortSignal.timeout(1000),
    }).catch(() => {});
  }
}
