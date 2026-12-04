import { createHash } from "node:crypto";
import { constants } from "node:fs";
import { access, lstat, readFile, realpath } from "node:fs/promises";
import { spawn, execFile, type ChildProcess } from "node:child_process";
import { promisify } from "node:util";
import { delimiter, dirname, isAbsolute, join, toNamespacedPath } from "node:path";
import { createConnection } from "node:net";
import { NativeWeChatClient, validateNativeBaseUrl } from "@agent-wechat/shared";
import type { WeChatNativeConfig } from "./types.js";
import { nativeConfigurationKey, resolveNativeToken } from "./native-secrets.ts";
const exec = promisify(execFile);
export type NativeHost = { client: NativeWeChatClient; forward: (path: string, init: RequestInit) => Promise<Response>; stop: () => Promise<void> };
function host(client: NativeWeChatClient, token: string, stop: NativeHost["stop"]): NativeHost {
  return {
    client,
    stop,
    forward: (path, init) => {
      if (!path.startsWith("v1/") || path.includes("://") || path.includes("\\")) throw new Error("Invalid native forwarding path");
      const headers = new Headers(init.headers);
      headers.set("Authorization", `Bearer ${token}`);
      return fetch(new URL(path, client.baseUrl), { ...init, headers, redirect: "error" });
    },
  };
}
export function requireNativeIdentity(value: any): void {
  if (
    value?.product !== "agent-wechat" ||
    value.backend !== "native" ||
    value.apiVersion !== 1 ||
    !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(value.version ?? "") ||
    !Array.isArray(value.capabilities) ||
    ["serve", "events", "profile-read", "text-send", "native-login"].some((capability) => !value.capabilities.includes(capability))
  ) {
    throw new Error("native_binary_incompatible: native v1 profile/events/login/text capabilities are required");
  }
}
/** Child startup receives credentials only through its private stdin pipe. */
export function nativeChildEnvironment(token: string, environment: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
  return Object.fromEntries(
    [
      "PATH",
      "HOME",
      "USERPROFILE",
      "APPDATA",
      "LOCALAPPDATA",
      "SystemRoot",
      "WINDIR",
      "XDG_CONFIG_HOME",
      "XDG_DATA_HOME",
      "TMPDIR",
      "TMP",
      "TEMP",
      "LANG",
      "LC_ALL",
      "TZ",
      "SSL_CERT_FILE",
      "SSL_CERT_DIR",
    ]
      .filter((name) => environment[name] !== undefined && environment[name] !== token)
      .map((name) => [name, environment[name]]),
  );
}
export function nativeHostTarget(
  platform = process.platform,
  arch = process.arch,
): { platform: string; arch: string; rustTarget: string; key: string; executable: string } {
  const cpu = arch === "arm64" ? "aarch64" : "x86_64";
  const suffix = ({ linux: "unknown-linux-gnu", darwin: "apple-darwin", win32: "pc-windows-msvc" } as Partial<Record<string, string>>)[platform];
  if (!suffix || !["x64", "arm64"].includes(arch) || (platform === "darwin" && arch !== "arm64"))
    throw new Error("native_binary_incompatible: unsupported host platform; use external mode for remote daemons");
  return {
    platform,
    arch,
    rustTarget: `${cpu}-${suffix}`,
    key: `${platform}-${arch}${platform === "linux" ? "-gnu" : ""}`,
    executable: platform === "win32" ? "wx.exe" : "wx",
  };
}
export function nativeExecutableFormat(bytes: Buffer, platform = process.platform): boolean {
  if (platform === "linux") return bytes.subarray(0, 4).equals(Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
  if (platform === "darwin") return bytes.subarray(0, 4).equals(Buffer.from([0xcf, 0xfa, 0xed, 0xfe]));
  if (platform === "win32" && bytes.length >= 64 && bytes[0] === 0x4d && bytes[1] === 0x5a) {
    const offset = bytes.readUInt32LE(60);
    return offset >= 64 && offset <= bytes.length - 4 && bytes.subarray(offset, offset + 4).equals(Buffer.from([0x50, 0x45, 0, 0]));
  }
  return false;
}
/** A verified native executable and the capabilities its `--json version` reports. */
export type NativeExecutable = { path: string; capabilities: readonly string[] };
/**
 * Arguments for the owned `wx serve`. A `wx` that can stop with the process that
 * started it gets `--exit-with-parent`, so a Gateway that crashes or is killed does
 * not leave its daemon holding the port. An older `wx` starts as before.
 */
export function managedServeArgs(dataDir: string, listen: string, serverConfig: string | undefined, capabilities: readonly string[]): string[] {
  const args = ["serve", "--data-dir", dataDir, "--token-stdin", "--listen", listen];
  if (capabilities.includes("serve-exit-with-parent")) args.push("--exit-with-parent");
  if (serverConfig) args.push("--server-config", serverConfig);
  return args;
}
export async function resolveNativeExecutable(
  explicit?: string,
  path = process.env.PATH ?? "",
  environment = nativeChildEnvironment(""),
): Promise<NativeExecutable> {
  const target = nativeHostTarget();
  let candidate = explicit;
  if (candidate && !isAbsolute(candidate)) throw new Error("native.executable must be absolute");
  if (!candidate) {
    for (const directory of path.split(delimiter).filter(isAbsolute)) {
      try {
        await access(join(directory, target.executable), constants.X_OK);
        candidate = join(directory, target.executable);
        break;
      } catch {}
      if (process.platform === "win32") {
        const payload = join(directory, "node_modules", "@agent-wechat", "cli", "scripts", "native-launcher.mjs");
        try {
          await access(payload);
          candidate = payload;
          break;
        } catch {}
      }
    }
  }
  if (!candidate) throw new Error("native_binary_missing: install native wx separately or configure its absolute path");
  candidate = await realpath(candidate);
  // Tested adapter for our npm launcher: execute the installed executable directly so
  // authenticated daemon pid can be bound to the child this service owns.
  if (candidate.replaceAll("\\", "/").endsWith("/scripts/native-launcher.mjs")) {
    const root = dirname(dirname(candidate));
    const pkg = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
    if (pkg.name !== "@agent-wechat/cli" || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(pkg.version)) throw new Error("Unsupported native CLI launcher");
    const manifest = JSON.parse(await readFile(join(root, "native-release.json"), "utf8"));
    const asset = manifest.assets?.find(
      (value: any) =>
        value.rustTarget === target.rustTarget &&
        value.platform === target.platform &&
        value.arch === target.arch &&
        (target.platform !== "linux" || value.libc === "gnu"),
    );
    if (manifest.version !== pkg.version || !asset || !/^[a-f0-9]{64}$/.test(asset.sha256)) throw new Error("Native CLI manifest is incompatible");
    candidate = await realpath(join(root, "native", pkg.version, target.key, target.executable));
    const bytes = await readFile(candidate);
    if (bytes.length !== asset.bytes || createHash("sha256").update(bytes).digest("hex") !== asset.sha256)
      throw new Error("Installed native executable checksum mismatch");
  }
  const stat = await lstat(candidate);
  if (!stat.isFile() || stat.isSymbolicLink()) throw new Error("Native executable must be a regular file");
  await access(candidate, constants.X_OK);
  if (!nativeExecutableFormat(await readFile(candidate))) throw new Error("native_binary_required: configure the actual native executable for this OS");
  const { stdout } = await exec(candidate, ["--json", "version"], { env: environment, timeout: 5000, maxBuffer: 65536 });
  const version = JSON.parse(stdout);
  requireNativeIdentity(version);
  if (version.target !== target.rustTarget) throw new Error("native_binary_incompatible: executable architecture differs from this host");
  return { path: candidate, capabilities: version.capabilities };
}
async function portOccupied(url: URL): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const socket = createConnection({ host: url.hostname.replace(/^\[|\]$/g, ""), port: Number(url.port || (url.protocol === "https:" ? 443 : 80)) });
    socket.setTimeout(1000);
    socket.once("connect", () => {
      socket.destroy();
      resolve(true);
    });
    socket.once("error", (error) => {
      socket.destroy();
      if ((error as NodeJS.ErrnoException).code === "ECONNREFUSED") resolve(false);
      else reject(new Error("Cannot establish managed listener ownership"));
    });
    socket.once("timeout", () => {
      socket.destroy();
      reject(new Error("Managed listener ownership check timed out"));
    });
  });
}
async function stopOwnedChild(child: ChildProcess, graceful?: () => Promise<void>): Promise<void> {
  if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
  await new Promise<void>((resolve) => {
    const kill = setTimeout(() => {
      if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    }, 5000);
    child.once("exit", () => {
      clearTimeout(kill);
      resolve();
    });
    if (graceful)
      void graceful().catch(() => {
        if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
      });
    else child.kill("SIGTERM");
  });
}
export async function startNativeHost(config: WeChatNativeConfig): Promise<NativeHost> {
  if (!config.accountId || !isAbsolute(config.consumerStateDir)) throw new Error("Native accountId and absolute consumerStateDir are required");
  const token = await resolveNativeToken(config);
  if (config.mode === "external") {
    if (!config.endpoint || config.executable || config.serverConfig || config.dataDir || config.listen)
      throw new Error("External native mode accepts endpoint/token references and never executable/process options");
    const client = new NativeWeChatClient({ baseUrl: config.endpoint, token });
    const status = await client.status();
    requireNativeIdentity(status.version);
    return host(client, token, async () => {});
  }
  if (
    config.mode !== "managed" ||
    config.endpoint ||
    !config.dataDir ||
    !isAbsolute(config.dataDir) ||
    (config.serverConfig && !isAbsolute(config.serverConfig))
  )
    throw new Error("Managed native mode requires absolute dataDir/config paths and no remote endpoint");
  const url = validateNativeBaseUrl(`http://${config.listen ?? "127.0.0.1:6174"}`);
  if (await portOccupied(url))
    throw new Error("native_owner_conflict: configured port is already owned; use external mode for an independently operated daemon");
  const executable = await resolveNativeExecutable(config.executable, undefined, nativeChildEnvironment(token));
  const client = new NativeWeChatClient({ baseUrl: url.href, token, timeoutMs: 1000 });
  const args = managedServeArgs(config.dataDir, url.host, config.serverConfig, executable.capabilities);
  const child = spawn(executable.path, args, { env: nativeChildEnvironment(token), stdio: ["pipe", "ignore", "pipe"], shell: false });
  // Drain stderr without copying account/device/transport details into Gateway logs.
  child.stderr?.on("data", () => {});
  let exited = false;
  child.once("exit", () => {
    exited = true;
  });
  child.once("error", () => {
    exited = true;
  });
  child.stdin?.on("error", () => {
    exited = true;
  });
  child.stdin?.end(`${token}\n`);
  try {
    const deadline = Date.now() + 15000;
    while (Date.now() < deadline) {
      if (exited) throw new Error("Native owned child exited before readiness");
      try {
        const status = await client.status();
        const canonical = await realpath(config.dataDir);
        const dataDir = process.platform === "win32" ? toNamespacedPath(canonical) : canonical;
        if (
          exited ||
          status.version.backend !== "native" ||
          status.version.apiVersion !== 1 ||
          status.pid !== child.pid ||
          status.dataDir !== dataDir ||
          typeof status.serverId !== "string" ||
          typeof status.ownershipGeneration !== "string"
        )
          throw new Error("native_owner_conflict: readiness identity does not match the owned process/store");
        requireNativeIdentity(status.version);
        return host(new NativeWeChatClient({ baseUrl: url.href, token }), token, () =>
          stopOwnedChild(child, async () => {
            const response = await fetch(new URL("v1/daemon/shutdown", url), {
              method: "POST",
              headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
              body: JSON.stringify({ pid: status.pid, serverId: status.serverId, ownershipGeneration: status.ownershipGeneration }),
              redirect: "error",
              signal: AbortSignal.timeout(3000),
            });
            if (!response.ok) throw new Error("Owned daemon refused graceful shutdown");
            await response.body?.cancel();
          }),
        );
      } catch (error) {
        if (String(error).includes("native_owner_conflict")) throw error;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
    throw new Error("Native owned child readiness timed out");
  } catch (error) {
    await stopOwnedChild(child);
    throw error;
  }
}
let active: { key: string; value: Promise<NativeHost> } | undefined;
export function ensureNativeHost(config: WeChatNativeConfig): Promise<NativeHost> {
  const key = nativeConfigurationKey(config);
  if (active && active.key !== key) throw new Error("Native service configuration changed; stop the owned generation before restart");
  if (!active) {
    const value = startNativeHost(config).catch((error) => {
      active = undefined;
      throw error;
    });
    active = { key, value };
  }
  return active.value;
}
export async function stopNativeHost(): Promise<void> {
  const prior = active;
  active = undefined;
  if (prior) await (await prior.value).stop();
}
