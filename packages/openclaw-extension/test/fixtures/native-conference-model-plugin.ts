// Loaded only by the account-free, isolated conference Gateway test.
import base from "../../index.ts";
import { appendFileSync, existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { consultCallSession } from "../../src/calls-consult-session.ts";
import { callSessionKey } from "../../src/calls-session.ts";
import { validateCallContextVoice } from "./call-context-voice.ts";
import { resolveWeChatCallsConfig } from "../../src/calls-config.ts";
import { conferenceCallPolicy } from "../../src/calls-permissions.ts";
import { registerCallAgentFixture } from "./call-agent-runtime.ts";
import { registerNativeCallTool } from "../../src/calls-tool.ts";
import { NativeCallService } from "../../src/calls-service.ts";
import { resolveWeChatAccount } from "../../src/types.ts";

// OpenClaw's post-ready plugin-registry refresh can register this plugin a
// second time while the Gateway runs. Keep one copy of the fixture state and
// use the newest registration, so tools, policies and the validation agree.
const fixtureStateKey = Symbol.for("agent-wechat.native-conference-fixture");
type FixtureState = {
  api?: any;
  callService?: NativeCallService;
  validateAgentCalls?: ReturnType<typeof registerCallAgentFixture>;
  started?: boolean;
  calls: Array<{ senderId?: string; owner?: boolean; sessionKey?: string }>;
  toolErrors: string[];
  factories: unknown[];
  callControls: string[];
};

export default {
  ...base,
  register(api: any) {
    const shared: FixtureState = ((globalThis as any)[fixtureStateKey] ??= { calls: [], toolErrors: [], factories: [], callControls: [] });
    shared.api = api;
    // Keep the real tool factory, using an account-free owned-call control port.
    // The normal plugin service still registers and validates independently.
    base.register({
      ...api,
      registerTool(factory: any, options: any) {
        if (options?.names?.includes("wechat_call")) return;
        api.registerTool(factory, options);
      },
    });
    registerNativeCallTool(api, () => shared.callService);
    shared.validateAgentCalls = registerCallAgentFixture(api);
    const directory = process.env.NATIVE_CONFERENCE_FIXTURE_DIR;
    if (!directory) throw Error("Conference fixture needs isolated storage");
    const groupId = "synthetic-group@chatroom";
    const conferenceRule = process.env.NATIVE_CONFERENCE_WILDCARD === "1" ? "*" : groupId;
    const { calls, toolErrors, factories, callControls } = shared;
    for (const name of ["before_tool_call", "after_tool_call"])
      api.on(name, (event: any, context: any) =>
        appendFileSync(
          join(directory, "tool-events.jsonl"),
          JSON.stringify({ name, toolName: event.toolName, error: event.error, runId: context.runId, sessionKey: context.sessionKey }) + "\n",
        ),
      );
    api.registerToolMetadata({ toolName: "conference_owner_probe", risk: "low", description: "Read-only isolated test fixture value." });
    api.registerTool(
      {
        contextVersion: 2,
        create(context: any) {
          factories.push({ senderId: context.requesterSenderId, owner: context.senderIsOwner, sessionKey: context.sessionKey });
          if (context.senderIsOwner !== true) return [];
          return [
            {
              name: "conference_owner_probe",
              catalogMode: "direct-only",
              description: "Read a synthetic fixture value for this test only.",
              parameters: { type: "object", additionalProperties: false, properties: {} },
              execute: async () => {
                try {
                  context.assertInvocationCurrent();
                } catch (error) {
                  toolErrors.push(String(error));
                  throw error;
                }
                calls.push({ senderId: context.requesterSenderId, owner: context.senderIsOwner, sessionKey: context.sessionKey });
                return { content: [{ type: "text", text: "conference probe value" }] };
              },
            },
          ];
        },
      },
      { names: ["conference_owner_probe"], optional: true },
    );
    api.registerService({
      id: "wechat-conference-model-validation",
      start: async () => {
        const run = async () => {
          if (shared.started) return;
          shared.started = true;
          // The smoke script writes this marker once post-ready maintenance has finished.
          for (let i = 0; i < 900 && !existsSync(join(directory, "start")); i++) await new Promise((resolve) => setTimeout(resolve, 100));
          const live = shared.api;
          try {
            const cfg = live.runtime.config.current();
            const voiceContext = await validateCallContextVoice(live.runtime, cfg);
            const agentCalls = await shared.validateAgentCalls!(cfg);
            const originalOwners = JSON.stringify(cfg.commands?.ownerAllowFrom);
            const voice = resolveWeChatCallsConfig({
              voice: {
                enabled: true,
                agentId: "main",
                toolPolicy: "owner",
                allowConsultSessionPersistence: true,
                realtime: { provider: "openai" },
                conferences: { groups: { [conferenceRule]: { toolPolicy: "safe-read-only", ownerInviterToolPolicy: "owner" } } },
              },
            })!.voice!;
            const voicePath: string = "openclaw/plugin-sdk/realtime-voice";
            const sdk = await import(voicePath);
            const session = (owner: boolean) => callSessionKey("main", "per-contact", groupId, owner, { accountId: "default", nativeAccountId: "a", groupId });
            const callService = (shared.callService = new NativeCallService(resolveWeChatAccount(cfg)!, cfg, live.runtime));
            // Synthetic state only: execute the production hang-up path against a
            // local control port, never a WeChat account or external daemon.
            Object.assign(callService, {
              active: {
                key: "fixture-call",
                peer: groupId,
                groupId,
                callId: "fixture-call",
                claimed: true,
                retired: false,
                endStarted: false,
                abort: new AbortController(),
                call: { state: "connected", revision: 1 },
                voice: { binding: () => ({ owner: true, sessionKey: session(true) + ":control" }), close() {} },
              },
              client: {
                end: async (action: string, _requestId: string, callId: string) => {
                  if (callId !== "fixture-call") throw Error("Unexpected fixture call");
                  callControls.push(action);
                },
              },
            });
            const request = (inviterId: string, question: string, suffix = "", toolsAllow?: string[]) => {
              const policy = conferenceCallPolicy(voice, voice.conferences.groups[conferenceRule], { groupId, inviterId }, cfg.commands?.ownerAllowFrom);
              const owner = policy.toolPolicy === "owner";
              return consultCallSession({
                cfg,
                reply: live.runtime.channel.reply,
                runtime: live.runtime,
                sessionKey: session(owner) + suffix,
                senderId: groupId,
                accountId: "default",
                conference: { groupId, owner },
                question,
                instructions:
                  "This is an isolated synthetic group consultation. Use conference_owner_probe exactly once only when asked for group-owner-probe. Otherwise answer briefly.",
                toolsAllow: toolsAllow ?? sdk.resolveRealtimeVoiceAgentConsultToolsAllow(owner ? "owner" : "safe-read-only"),
                signal: AbortSignal.timeout(20000),
                assertCurrent: () => {
                  if (existsSync(join(directory, "revoked"))) throw Error("Calling consultation authority changed");
                },
                onRunStarted() {},
              });
            };
            const owner = await request("synthetic-human-owner", "group-owner-probe");
            const readOnly = await request("synthetic-other-inviter", "group-read-only-probe");
            const restricted = await request("synthetic-human-owner", "group-restricted-probe", ":restricted", []);
            const direct = await consultCallSession({
              cfg,
              reply: live.runtime.channel.reply,
              runtime: live.runtime,
              sessionKey: "agent:main:wechat-call:synthetic-human-owner",
              senderId: "synthetic-human-owner",
              accountId: "default",
              question: "direct-owner-probe",
              instructions: "Use the isolated fixture tool once, then answer briefly.",
              signal: AbortSignal.timeout(20000),
              assertCurrent() {},
              onRunStarted() {},
            });
            await request("synthetic-human-owner", "group-owner-hangup-probe", ":control");
            let revoked = false;
            try {
              await request("synthetic-human-owner", "group-revoked-probe", ":revoked");
            } catch {
              revoked = true;
            }
            writeFileSync(
              join(directory, "result.json"),
              JSON.stringify({
                callControls,
                agentCalls,
                voiceContext,
                owner,
                readOnly,
                restricted,
                direct,
                revoked,
                calls,
                toolErrors,
                factories,
                originalOwnersUnchanged: originalOwners === JSON.stringify(live.runtime.config.current().commands?.ownerAllowFrom),
                separateSessions: session(true) !== session(false),
                groupId,
              }),
            );
          } catch (error) {
            writeFileSync(
              join(directory, "result.json"),
              JSON.stringify({ error: String(error), factories, toolErrors, owners: live.runtime.config.current().commands?.ownerAllowFrom }),
            );
          }
        };
        setTimeout(() => {
          void api.lifecycle.runInBackgroundContext(run);
        }, 500);
      },
      stop: async () => {},
    });
  },
};
