import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, "..", "..");
const packageScript = join(here, "package.mjs");

const requiredFiles = [
  "native-release.json",
  "LICENSE",
  "THIRD_PARTY_NOTICES.txt",
  "scripts/native-launcher.mjs",
  "scripts/native-runtime.mjs",
  "scripts/native-install.mjs",
  "scripts/native-path.mjs",
  "scripts/stable-binary.mjs",
];

async function writeMockModules(directory) {
  await writeFile(
    join(directory, "stub-fs.mjs"),
    `const busy = () => Object.assign(new Error("resource busy or locked"), { code: process.env.MOCK_RM_CODE ?? "EBUSY" });
export async function mkdtemp() { return "/mock/wx-native-pack-smoke"; }
export async function readFile(path) {
  const text = String(path);
  if (text.endsWith("package.json")) return JSON.stringify({ version: "1.2.3", bin: {} });
  if (text.endsWith(".json") && text.includes("native-")) return JSON.stringify({ version: "1.2.3" });
  return "notice\\n";
}
export async function rm() { throw busy(); }
export async function cp() {}
export async function mkdir() {}
export async function writeFile() {}
export async function copyFile() {}
export async function symlink() {}
`,
  );
  await writeFile(
    join(directory, "stub-cp.mjs"),
    `export function execFile(command, args, options, callback) {
  if (typeof options === "function") { callback = options; options = {}; }
  const done = (error, stdout = "", stderr = "") => process.nextTick(() => callback(error, { stdout, stderr }));
  if (args.includes("pack")) {
    done(null, JSON.stringify([{ filename: "agent-wechat-cli-1.2.3.tgz", files: ${JSON.stringify(requiredFiles)}.map((path) => ({ path })) }]));
    return;
  }
  if (args[0] === "tar") return done(null);
  if (args.some((arg) => String(arg).endsWith("native-launcher.mjs"))) {
    if (args.includes("version")) {
      if (options?.env) {
        return done(null, JSON.stringify({
          product: "agent-wechat",
          backend: "native",
          version: "1.2.3",
          target: "x86_64-pc-windows-msvc",
          capabilities: ["serve"],
        }));
      }
      return done(new Error("native binary is not installed"));
    }
    if (args.includes("dial")) return done(null, "--input-device --output-device");
    if (args.includes("devices")) return done(null, "local microphone, speaker and camera devices");
  }
  done(null);
}
`,
  );
  await writeFile(
    join(directory, "stub-runtime.mjs"),
    `export const assetName = () => "wx.exe";
export const manifestName = (version) => "native-" + version + ".json";
export const targetFor = () => ({ rustTarget: "x86_64-pc-windows-msvc" });
export const validateManifest = () => {};
`,
  );
  await writeFile(
    join(directory, "loader.mjs"),
    `import { pathToFileURL } from "node:url";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
const directory = dirname(fileURLToPath(import.meta.url));
const mapped = {
  "node:fs/promises": pathToFileURL(join(directory, "stub-fs.mjs")).href,
  "node:child_process": pathToFileURL(join(directory, "stub-cp.mjs")).href,
};
export async function resolve(specifier, context, nextResolve) {
  if (mapped[specifier]) return { url: mapped[specifier], shortCircuit: true };
  if (specifier.endsWith("native-runtime.mjs")) {
    return { url: pathToFileURL(join(directory, "stub-runtime.mjs")).href, shortCircuit: true };
  }
  return nextResolve(specifier, context);
}
`,
  );
}

function runPackage(loaderPath, env = {}) {
  return new Promise((resolveRun) => {
    const child = spawn(process.execPath, ["--experimental-loader", pathToFileURL(loaderPath).href, packageScript], {
      cwd: repoRoot,
      env: { ...process.env, ...env },
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("close", (code) => resolveRun({ code, stdout, stderr }));
  });
}

test("package smoke cleanup tolerates EBUSY from Windows temporary folder removal", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "wx-package-cleanup-"));
  t.after(() => rm(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }));
  await writeMockModules(directory);
  const result = await runPackage(join(directory, "loader.mjs"));
  assert.equal(result.code, 0, result.stderr);
  assert.match(result.stderr, /Warning: could not remove temporary folder .* \(EBUSY\)/);
});
