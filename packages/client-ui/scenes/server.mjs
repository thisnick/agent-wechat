// The server the scenes and journeys load the UI from. Like scripts/dev.mjs it
// answers the `/__dev/*` bootstrap the browser build uses and forwards `/v1` to a
// hub, but the hub can be swapped between scenes so one server serves a fresh
// synthetic hub per scene. The app only starts a browser session in a development
// build, so the scenes load one: built once per run (`buildUi`) and served as a few
// files, instead of the dev server's module per source file on every page load.
import http from "node:http";
import net from "node:net";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build, createServer, preview } from "vite";

const packageDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** Vite treats port 0 as "default", so ask the OS for a free port first. */
function freePort() {
  return new Promise((done, reject) => {
    const probe = net.createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const { port } = probe.address();
      probe.close(() => done(port));
    });
  });
}

/**
 * Builds the UI in development mode (React's development build and the dev-only hub
 * bootstrap, as the dev server has) into `outDir`, for `startUiServer({ bundle })`.
 */
export async function buildUi(outDir) {
  // A build is a production build unless NODE_ENV says otherwise, whatever its mode.
  const nodeEnv = process.env.NODE_ENV;
  process.env.NODE_ENV = "development";
  try {
    await build({
      root: packageDir,
      mode: "development",
      configFile: false,
      logLevel: "error",
      clearScreen: false,
      build: { outDir, emptyOutDir: true, minify: false, reportCompressedSize: false, chunkSizeWarningLimit: Number.POSITIVE_INFINITY },
    });
  } finally {
    if (nodeEnv === undefined) delete process.env.NODE_ENV;
    else process.env.NODE_ENV = nodeEnv;
  }
}

/**
 * Serves `bundle`, a folder `buildUi` wrote, or else the sources through the Vite dev
 * server; `cachePrefix` names the dev server's dependency cache, so the scenes and the
 * journeys can run at the same time.
 */
export async function startUiServer({ bundle, cachePrefix = ".vite-scenes" } = {}) {
  /** The stack the scene in progress runs against. */
  let current = null;
  let origin = "";
  const json = (res, status, value) => {
    res.statusCode = status;
    res.setHeader("Cache-Control", "no-store");
    res.setHeader("Content-Type", "application/json");
    res.end(JSON.stringify(value));
  };
  const hub = async (req, res, next) => {
    const url = req.url ?? "";
    if (url.startsWith("/v1/")) {
      if (!current) return json(res, 503, {});
      const target = new URL(current.hub.endpoint);
      const upstream = http.request({ host: target.hostname, port: target.port, method: req.method, path: url, headers: req.headers }, (response) => {
        res.writeHead(response.statusCode ?? 502, response.headers);
        response.pipe(res);
      });
      upstream.on("error", () => {
        if (!res.headersSent) json(res, 502, {});
        else res.destroy();
      });
      res.on("close", () => upstream.destroy());
      req.pipe(upstream);
      return;
    }
    if (!url.startsWith("/__dev/")) return next();
    if (!current) return json(res, 503, {});
    const path = url.split("?")[0];
    if (path === "/__dev/session" && req.method === "GET") return json(res, 200, { endpoint: origin, token: current.hub.token, simulator: true });
    if (path === "/__dev/connections") return json(res, 200, []);
    if (path === "/__dev/state" && req.method === "GET") {
      try {
        return json(res, 200, { clock: await current.clock() });
      } catch {
        return json(res, 503, {});
      }
    }
    if (path === "/__dev/control" && req.method === "POST") {
      try {
        let body = "";
        for await (const chunk of req) {
          body += chunk;
          if (body.length > 16384) throw new Error("too large");
        }
        await current.control(JSON.parse(body));
        return json(res, 200, {});
      } catch {
        return json(res, 400, {});
      }
    }
    return json(res, 404, {});
  };
  const plugin = {
    name: "scene-hub",
    configureServer: (server) => void server.middlewares.use(hub),
    configurePreviewServer: (server) => void server.middlewares.use(hub),
  };
  const options = { root: packageDir, configFile: false, logLevel: "warn", clearScreen: false, plugins: [plugin] };
  const listen = { host: "127.0.0.1", port: await freePort(), strictPort: true };
  let server;
  if (bundle) {
    server = await preview({ ...options, build: { outDir: bundle }, preview: listen });
  } else {
    server = await createServer({
      ...options,
      cacheDir: join(packageDir, `node_modules/${cachePrefix}-${process.env.TEST_PARALLEL_INDEX ?? "local"}`),
      server: { ...listen, hmr: false, watch: null },
    });
    await server.listen();
  }
  origin = `http://127.0.0.1:${server.httpServer.address().port}`;
  return {
    origin,
    /** Points the UI at a stack until the next call; `null` detaches it. */
    attach(stack) {
      current = stack;
    },
    close: () => server.close(),
  };
}
