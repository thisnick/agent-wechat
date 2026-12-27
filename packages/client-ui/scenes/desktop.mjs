// Stands in for the desktop app's native side so scenes can show desktop-only
// screens in a plain browser. The UI detects the desktop app through
// `globalThis.isTauri` and calls native commands through
// `window.__TAURI_INTERNALS__.invoke`; this answers those calls from fixed data.

/**
 * Desktop settings as `desktop_settings` returns them after an earlier run of the
 * app left its hub running on the local port.
 */
export const LEFTOVER_HUB_SETTINGS = {
  connections: [
    { id: "local", name: "This device", endpoint: "http://127.0.0.1:6174", local: true },
    { id: "lab", name: "Lab", endpoint: "https://lab.example:8448", local: false },
  ],
  active: "local",
  localPort: 6174,
  networkPort: 6175,
  networkEnabled: false,
  networkAddresses: [],
  certificate: null,
  cliPath: "/Applications/AgentWechat.app/Contents/MacOS/wx",
  notificationsEnabled: true,
  notificationSoundEnabled: true,
  notificationStatus: "Connect to a hub to receive notifications",
  keepLocalHubRunning: false,
  localHubError: "An earlier AgentWechat session left its hub running on port 6174",
  leftoverHub: true,
  localHubStatus: {
    state: "failed",
    reason: "An earlier AgentWechat session left its hub running on port 6174",
    leftover: true,
    portInUseByOther: false,
  },
};

export const CRASHED_HUB_SETTINGS = {
  ...LEFTOVER_HUB_SETTINGS,
  localHubError: "The local hub exited unexpectedly (signal 9). Existing profiles were preserved.",
  leftoverHub: false,
  localHubStatus: {
    state: "crashed",
    reason: "The local hub exited unexpectedly (signal 9). Existing profiles were preserved.",
    leftover: false,
    portInUseByOther: false,
  },
};

export const OFFICIAL_CONFLICT_HUB_SETTINGS = {
  ...LEFTOVER_HUB_SETTINGS,
  localHubError: "Official WeChat is running on this device. Quit official WeChat before starting this device's hub so only one app writes to your profile.",
  leftoverHub: false,
  localHubStatus: {
    state: "official_conflict",
    reason: "Official WeChat is running on this device. Quit official WeChat before starting this device's hub so only one app writes to your profile.",
    leftover: false,
    portInUseByOther: false,
  },
};

export const STOPPED_HUB_SETTINGS = {
  ...LEFTOVER_HUB_SETTINGS,
  localHubError: null,
  leftoverHub: false,
  localHubStatus: {
    state: "stopped",
    reason: "This device's hub was stopped and will not restart automatically.",
    leftover: false,
    portInUseByOther: false,
  },
};

/**
 * Makes the page look like the desktop app before it loads. `bootstrapError`, when
 * set, is how opening the selected hub fails; `settings` answers `desktop_settings`.
 * With `ownHub`, the app opens the scene's hub as the one it runs itself, and requests
 * to it go through the page. Any other command resolves to `null`.
 */
export async function desktopBridge(page, { bootstrapError = null, settings = null, ownHub = false }) {
  await page.addInitScript(
    ({ bootstrapError, settings, ownHub }) => {
      let callbacks = 0;
      const uploads = new Map();
      // The frames the native side sends for a response: a type byte, then its data.
      const DATA = 0;
      const END = 1;
      const request = async ({ request: { id, path, method, headers, body }, channel }) => {
        const { token } = await (await fetch("/__dev/session")).json();
        const response = await fetch(path, {
          method,
          headers: { ...headers, Authorization: `Bearer ${token}` },
          body: body ? new Blob(uploads.get(id)) : undefined,
        });
        uploads.delete(id);
        const send = (type, data = []) => channel.onmessage(Uint8Array.of(type, ...data).buffer);
        void (async () => {
          for await (const chunk of response.body ?? []) send(DATA, chunk);
          send(END);
        })();
        return { status: response.status, headers: Object.fromEntries(response.headers) };
      };
      globalThis.isTauri = true;
      window.__TAURI_INTERNALS__ = {
        metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
        transformCallback: () => ++callbacks,
        unregisterCallback: () => {},
        convertFileSrc: (path) => path,
        invoke: async (command, args, options) => {
          if (command === "desktop_bootstrap") {
            if (bootstrapError) throw bootstrapError;
            return ownHub ? { id: "local", endpoint: location.origin, local: true } : null;
          }
          if (command === "http_body_begin") uploads.set(args.id, []);
          if (command === "http_body_chunk") uploads.get(options.headers["x-upload-id"]).push(args);
          if (command === "http_request") return request(args);
          if (command === "desktop_settings") return settings;
          if (command === "desktop_save_token_file") return true;
          if (command === "plugin:autostart|is_enabled") return false;
          return null;
        },
      };
    },
    { bootstrapError, settings, ownHub },
  );
}
