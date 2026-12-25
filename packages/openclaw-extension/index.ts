import type { OpenClawPluginApi } from "openclaw/plugin-sdk/core";
import type { OpenClawPluginConfigSchema } from "openclaw/plugin-sdk/core";
import { nativePluginConfigSchema } from "./src/native-config.js";
import { listWeChatAccountIds, resolveWeChatAccount } from "./src/types.js";
import { ensureNativeHost, stopNativeHost } from "./src/native-host.js";
import { wechatPlugin } from "./src/channel.js";
import { setWeChatRuntime } from "./src/runtime.js";
import { registerNativeFacade } from "./src/native-facade.js";
import { registerNativePreparedBoundary } from "./src/native-prepared-boundary.js";
import { registerNativeHistoryTools } from "./src/native-history-tools.js";
import { registerNativeShareTools } from "./src/native-share-tool.js";
import { registerNativeContactCardTools } from "./src/native-contact-card-tool.js";
import { registerNativeForwardTools } from "./src/native-forward-tool.js";
import { registerNativeRecallTools } from "./src/native-recall-tools.js";
import { registerNativeStickerTools } from "./src/native-sticker-tool.js";
import { registerNativeContactTools } from "./src/native-contact-tool.js";
import { registerNativeTextStatusTool } from "./src/native-text-status-tool.js";
import { registerNativeOfficialAccountsTools } from "./src/native-official-accounts-tool.js";
import { registerNativeGroupTools } from "./src/native-group-tool.js";
import { registerNativeLoginTool } from "./src/native-login.js";
import { NativeCallService } from "./src/calls-service.js";
import { registerNativeCallTool } from "./src/calls-tool.js";
import { installCallConsultAuthority } from "./src/calls-consult-authority.js";

const plugin: {
  id: string;
  name: string;
  description: string;
  configSchema: OpenClawPluginConfigSchema;
  register: (api: OpenClawPluginApi) => void;
} = {
  id: "agent-wechat",
  name: "WeChat",
  description: "WeChat channel for the standalone native daemon",
  configSchema: { jsonSchema: nativePluginConfigSchema, uiHints: { "native.token": { sensitive: true } } },
  register(api: OpenClawPluginApi) {
    setWeChatRuntime(api.runtime);
    const cfg = api.config;
    const enabled = (config: typeof cfg) =>
      listWeChatAccountIds(config)
        .map((id) => resolveWeChatAccount(config, id))
        .filter((account) => account?.enabled);
    const connections = enabled(cfg).flatMap((account) => (account?.native ? [account.native] : []));
    api.registerChannel({ plugin: wechatPlugin });
    registerNativeHistoryTools(api);
    registerNativeShareTools(api);
    registerNativeContactCardTools(api);
    registerNativeForwardTools(api);
    registerNativeRecallTools(api);
    registerNativeGroupTools(api);
    registerNativeContactTools(api);
    registerNativeTextStatusTool(api);
    registerNativeOfficialAccountsTools(api);
    registerNativeStickerTools(api);
    registerNativeLoginTool(api);
    let calls: NativeCallService | undefined;
    registerNativeCallTool(api, () => calls);
    installCallConsultAuthority(api);
    const stopFacade = connections[0] ? registerNativeFacade(api, connections[0], connections) : () => {};
    const prepareInput = (policy: string | undefined) => policy !== undefined && policy !== "on_inbound";
    const needsPreparedBoundary = connections.some((native) => prepareInput(native.readPolicy));
    const stopPreparedBoundary = needsPreparedBoundary ? registerNativePreparedBoundary(api) : () => {};
    api.registerService({
      id: "agent-wechat-native",
      reload: { configPrefixes: ["plugins.entries.agent-wechat.config", "channels.agent-wechat", "secrets"] },
      start: async (context) => {
        const accounts = enabled(context.config);
        const account = accounts.find((entry) => entry?.calls) ?? accounts[0];
        if (account?.native && account.enabled) await ensureNativeHost(account.native);
        if (account?.native && account.enabled && account.calls) {
          const started = new NativeCallService(account, context.config, api.runtime, {
            logAudioTrace: (line) => context.logger.info(line),
            warn: (line) => context.logger.warn(line),
            info: (line) => context.logger.info(line),
            runInBackgroundContext: api.lifecycle?.runInBackgroundContext,
            stateDir: context.stateDir,
          });
          calls = started;
          await started.start();
          if (calls === started && started.status().state === "unavailable") context.logger.warn("WeChat calling unavailable; messaging remains active");
        }
      },
      stop: async () => {
        const activeCalls = calls;
        calls = undefined;
        await activeCalls?.stop();
        stopFacade();
        stopPreparedBoundary();
        await stopNativeHost();
      },
    });
  },
};

export default plugin;
