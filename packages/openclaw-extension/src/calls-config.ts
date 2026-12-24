import { bindCallVoiceSecret } from "./calls-secrets.ts";
import { CALL_SESSION_KEY_PATTERN, isCallSessionKey, MAX_CALL_SESSION_KEY_LENGTH } from "./calls-session.ts";

const consultPolicies = ["auto", "substantive", "always"] as const;
const consultThinkingLevels = ["off", "minimal", "low", "medium", "high", "xhigh", "adaptive", "max", "ultra"] as const;
type ConsultPolicy = (typeof consultPolicies)[number];
type ConsultThinkingLevel = (typeof consultThinkingLevels)[number];
const fastContextSources = ["memory", "sessions"] as const;
type FastContextSource = (typeof fastContextSources)[number];
/** OpenClaw's memory/session lookup that can answer a consultation without an agent run. */
export type ResolvedCallFastContextConfig = {
  enabled: boolean;
  timeoutMs: number;
  maxResults: number;
  sources: FastContextSource[];
  fallbackToConsult: boolean;
};
export const callSessionScopes = ["per-contact", "per-call"] as const;
/** Realtime speech providers a bidi call can use; each keeps its key under realtime.providers.<id>. */
export const callRealtimeProviders = ["openai", "google"] as const;
export type CallRealtimeProvider = (typeof callRealtimeProviders)[number];
export const isCallRealtimeProvider = (value: unknown): value is CallRealtimeProvider => callRealtimeProviders.includes(value as CallRealtimeProvider);
export type CallSessionScope = (typeof callSessionScopes)[number];
export type WeChatConferenceGroupConfig = {
  autoJoin?: boolean;
  autoJoinAllowFrom?: string[];
  toolPolicy?: "none" | "safe-read-only" | "owner";
  ownerInviterToolPolicy?: "none" | "safe-read-only" | "owner";
  sessionKey?: string;
};
export type ResolvedWeChatConferenceGroupConfig = {
  autoJoin: boolean;
  autoJoinAllowFrom?: string[];
  toolPolicy: "none" | "safe-read-only" | "owner";
  ownerInviterToolPolicy?: "none" | "safe-read-only" | "owner";
  sessionKey?: string;
};

/** Calling permissions and providers are configured independently for each type. */
export type WeChatVoiceCallsConfig = {
  enabled?: boolean;
  mode?: "bidi" | "agent";
  transcription?: { provider?: string; model?: string; language?: string; apiKey?: unknown };
  inboundPolicy?: "disabled" | "allowlist";
  inboundAllowFrom?: string[];
  outboundPolicy?: "disabled" | "allowlist";
  outboundAllowTo?: string[];
  outboundToolAllowFrom?: string[];
  /** Exact group IDs override the optional "*" rule. An empty map disables conferences. */
  conferences?: { groups?: Record<string, WeChatConferenceGroupConfig> };
  agentId?: string;
  realtime?: {
    provider?: string;
    model?: string;
    voice?: string;
    instructions?: string;
    agentContext?: { enabled?: boolean };
    recentContext?: { enabled?: boolean; maxMessages?: number };
    consultPolicy?: ConsultPolicy;
    consultThinkingLevel?: ConsultThinkingLevel;
    consultFastMode?: boolean;
    fastContext?: { enabled?: boolean; timeoutMs?: number; maxResults?: number; sources?: FastContextSource[]; fallbackToConsult?: boolean };
    providers?: { openai?: { apiKey?: unknown }; google?: { apiKey?: unknown } };
  };
  toolPolicy?: "none" | "safe-read-only" | "owner";
  /** Host agent consultation creates its own session; opt in to that retention. */
  allowConsultSessionPersistence?: boolean;
  consultation?: { timeoutMs?: number; inboundSessionKey?: string; summary?: boolean; recentMessages?: number };
  /** Which session consultations run in, as in OpenClaw's voice-call plugin. */
  sessionScope?: CallSessionScope;
  maxDurationSeconds?: number;
};
export type WeChatCallsConfig = { voice?: WeChatVoiceCallsConfig; video?: { enabled?: boolean } };
export type ResolvedWeChatVoiceCallsConfig = Required<Omit<WeChatVoiceCallsConfig, "realtime" | "consultation" | "conferences" | "transcription">> & {
  transcription: { provider: string; model?: string; language?: string };
  conferences: { groups: Record<string, ResolvedWeChatConferenceGroupConfig> };
  realtime: {
    provider: string;
    model?: string;
    voice?: string;
    instructions?: string;
    agentContext: { enabled: boolean };
    recentContext: { enabled: boolean; maxMessages: number };
    consultPolicy: ConsultPolicy;
    consultThinkingLevel?: ConsultThinkingLevel;
    consultFastMode?: boolean;
    fastContext: ResolvedCallFastContextConfig;
  };
  consultation: { timeoutMs: number; inboundSessionKey?: string; summary: boolean; recentMessages: number };
};
export type ResolvedWeChatCallsConfig = { voice?: ResolvedWeChatVoiceCallsConfig; video: { enabled: boolean } };
/** Use the same exact-rule precedence for call admission and consultation. */
export function resolveConferenceGroupConfig(voice: ResolvedWeChatVoiceCallsConfig, groupId: string): ResolvedWeChatConferenceGroupConfig | undefined {
  if (groupId === "*" || !groupId.endsWith("@chatroom")) return;
  return Object.hasOwn(voice.conferences.groups, groupId) ? voice.conferences.groups[groupId] : voice.conferences.groups["*"];
}
const identifier = (value: unknown): value is string =>
  typeof value === "string" && value.length > 0 && value.length <= 200 && !/[\u0000-\u001f\u007f]/.test(value);
const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
function names(value: unknown, allowWildcard = false): string[] {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > 128 || value.some((name) => !identifier(name) || (!allowWildcard && name === "*")))
    throw Error("Invalid calling allowlist");
  return [...new Set(value)];
}
function conferenceGroups(
  value: WeChatVoiceCallsConfig["conferences"],
  toolPolicy: ResolvedWeChatVoiceCallsConfig["toolPolicy"],
): Record<string, ResolvedWeChatConferenceGroupConfig> {
  if (value === undefined) return {};
  if (!object(value) || Object.keys(value).some((key) => key !== "groups") || (value.groups !== undefined && !object(value.groups)))
    throw Error("Invalid conference configuration");
  const entries = Object.entries(value.groups ?? {});
  if (entries.length > 128) throw Error("Too many conference groups");
  const groups = Object.create(null) as Record<string, ResolvedWeChatConferenceGroupConfig>;
  for (const [id, group] of entries) {
    if (
      !identifier(id) ||
      (id !== "*" && !id.endsWith("@chatroom")) ||
      !object(group) ||
      Object.keys(group).some((key) => !["autoJoin", "autoJoinAllowFrom", "toolPolicy", "ownerInviterToolPolicy", "sessionKey"].includes(key)) ||
      (group.autoJoin !== undefined && typeof group.autoJoin !== "boolean") ||
      (id === "*" && group.autoJoin === true && group.autoJoinAllowFrom === undefined) ||
      ![undefined, "none", "safe-read-only", "owner"].includes(group.toolPolicy) ||
      ![undefined, "none", "safe-read-only", "owner"].includes(group.ownerInviterToolPolicy) ||
      ((group.toolPolicy === "owner" || group.ownerInviterToolPolicy === "owner") && toolPolicy !== "owner") ||
      (group.sessionKey !== undefined && !isCallSessionKey(group.sessionKey))
    )
      throw Error("Invalid conference group policy");
    groups[id] = {
      autoJoin: group.autoJoin === true,
      ...(group.autoJoinAllowFrom !== undefined ? { autoJoinAllowFrom: names(group.autoJoinAllowFrom, true) } : {}),
      toolPolicy: toolPolicy === "none" ? "none" : (group.toolPolicy ?? "safe-read-only"),
      ...(group.ownerInviterToolPolicy !== undefined ? { ownerInviterToolPolicy: group.ownerInviterToolPolicy } : {}),
      sessionKey: group.sessionKey,
    };
  }
  return groups;
}
function fastContextConfig(value: unknown): ResolvedCallFastContextConfig {
  const fast = value ?? {};
  if (
    !object(fast) ||
    Object.keys(fast).some((key) => !["enabled", "timeoutMs", "maxResults", "sources", "fallbackToConsult"].includes(key)) ||
    (fast.enabled !== undefined && typeof fast.enabled !== "boolean") ||
    (fast.fallbackToConsult !== undefined && typeof fast.fallbackToConsult !== "boolean") ||
    (fast.timeoutMs !== undefined && (!Number.isInteger(fast.timeoutMs) || (fast.timeoutMs as number) < 100 || (fast.timeoutMs as number) > 10000)) ||
    (fast.maxResults !== undefined && (!Number.isInteger(fast.maxResults) || (fast.maxResults as number) < 1 || (fast.maxResults as number) > 10)) ||
    (fast.sources !== undefined &&
      (!Array.isArray(fast.sources) ||
        fast.sources.length === 0 ||
        fast.sources.some((source) => !fastContextSources.includes(source)) ||
        new Set(fast.sources).size !== fast.sources.length))
  )
    throw Error("Invalid calling configuration");
  return {
    enabled: fast.enabled === true,
    timeoutMs: (fast.timeoutMs as number | undefined) ?? 800,
    maxResults: (fast.maxResults as number | undefined) ?? 3,
    sources: (fast.sources as FastContextSource[] | undefined) ?? [...fastContextSources],
    fallbackToConsult: fast.fallbackToConsult === true,
  };
}
/**
 * The selected provider's configured key. An unsupported provider is never given a key
 * (preflight rejects it); its OpenAI key still counts towards the configuration key.
 */
function realtimeProviderApiKey(realtime: NonNullable<WeChatVoiceCallsConfig["realtime"]>): unknown {
  const provider = realtime.provider ?? "openai";
  return realtime.providers?.[isCallRealtimeProvider(provider) ? provider : "openai"]?.apiKey;
}
function voiceConfig(value: WeChatVoiceCallsConfig | undefined): ResolvedWeChatVoiceCallsConfig | undefined {
  if (!value || value.enabled !== true) return undefined;
  const mode = value.mode ?? "bidi";
  const realtime = value.realtime ?? (mode === "agent" ? { provider: "openai" } : undefined);
  const transcription = value.transcription ?? {};
  const agentContext = realtime?.agentContext;
  const recentContext = realtime?.recentContext;
  const consultation = value.consultation ?? {};
  if (
    !["bidi", "agent"].includes(mode) ||
    !object(transcription) ||
    Object.keys(transcription).some((key) => !["provider", "model", "language", "apiKey"].includes(key)) ||
    [transcription.provider, transcription.model, transcription.language].some((item) => item !== undefined && !identifier(item)) ||
    (mode === "agent" && value.allowConsultSessionPersistence !== true) ||
    !object(realtime) ||
    !identifier(realtime.provider ?? (mode === "agent" ? "openai" : undefined)) ||
    !identifier(value.agentId) ||
    ![undefined, "disabled", "allowlist"].includes(value.inboundPolicy) ||
    ![undefined, "disabled", "allowlist"].includes(value.outboundPolicy) ||
    ![undefined, "none", "safe-read-only", "owner"].includes(value.toolPolicy) ||
    [realtime.model, realtime.voice].some((item) => item !== undefined && !identifier(item)) ||
    (consultation.inboundSessionKey !== undefined && !isCallSessionKey(consultation.inboundSessionKey)) ||
    (consultation.summary !== undefined && typeof consultation.summary !== "boolean") ||
    (consultation.recentMessages !== undefined &&
      (!Number.isInteger(consultation.recentMessages) || consultation.recentMessages < 0 || consultation.recentMessages > 50)) ||
    (value.sessionScope !== undefined && !callSessionScopes.includes(value.sessionScope)) ||
    (recentContext !== undefined &&
      (!object(recentContext) ||
        Object.keys(recentContext).some((key) => !["enabled", "maxMessages"].includes(key)) ||
        (recentContext.enabled !== undefined && typeof recentContext.enabled !== "boolean") ||
        (recentContext.maxMessages !== undefined &&
          (!Number.isInteger(recentContext.maxMessages) || recentContext.maxMessages < 1 || recentContext.maxMessages > 50)))) ||
    (realtime.consultPolicy !== undefined && !consultPolicies.includes(realtime.consultPolicy)) ||
    (realtime.consultThinkingLevel !== undefined && !consultThinkingLevels.includes(realtime.consultThinkingLevel)) ||
    (realtime.consultFastMode !== undefined && typeof realtime.consultFastMode !== "boolean") ||
    (realtime.instructions !== undefined &&
      (typeof realtime.instructions !== "string" ||
        realtime.instructions.length > 4000 ||
        /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(realtime.instructions))) ||
    (agentContext !== undefined &&
      (!object(agentContext) ||
        Object.keys(agentContext).some((key) => key !== "enabled") ||
        (agentContext.enabled !== undefined && typeof agentContext.enabled !== "boolean")))
  )
    throw Error("Invalid calling configuration");
  const maxDurationSeconds = value.maxDurationSeconds ?? 3600;
  const timeoutMs = consultation.timeoutMs ?? 30000;
  if (!Number.isInteger(maxDurationSeconds) || maxDurationSeconds < 30 || maxDurationSeconds > 86400) throw Error("Invalid calling duration");
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1000 || timeoutMs > 120000) throw Error("Invalid calling consultation timeout");
  if ((value.toolPolicy === "safe-read-only" || value.toolPolicy === "owner") && value.allowConsultSessionPersistence !== true)
    throw Error("Calling consultation requires opting in to host session persistence");
  const toolPolicy = value.toolPolicy ?? (value.allowConsultSessionPersistence === true ? "safe-read-only" : "none");
  return bindCallVoiceSecret(
    {
      enabled: true,
      mode,
      transcription: { provider: transcription.provider ?? "openai", model: transcription.model, language: transcription.language },
      inboundPolicy: value.inboundPolicy ?? "disabled",
      inboundAllowFrom: names(value.inboundAllowFrom, true),
      outboundPolicy: value.outboundPolicy ?? "disabled",
      outboundAllowTo: names(value.outboundAllowTo),
      outboundToolAllowFrom: names(value.outboundToolAllowFrom),
      agentId: value.agentId,
      realtime: {
        provider: realtime.provider ?? "openai",
        model: realtime.model,
        voice: realtime.voice,
        instructions: realtime.instructions,
        agentContext: { enabled: agentContext?.enabled === true },
        recentContext: { enabled: recentContext?.enabled === true, maxMessages: recentContext?.maxMessages ?? 10 },
        consultPolicy: realtime.consultPolicy ?? "auto",
        consultThinkingLevel: realtime.consultThinkingLevel,
        consultFastMode: realtime.consultFastMode,
        fastContext: fastContextConfig(realtime.fastContext),
      },
      toolPolicy,
      conferences: { groups: conferenceGroups(value.conferences, toolPolicy) },
      allowConsultSessionPersistence: value.allowConsultSessionPersistence === true,
      consultation: {
        timeoutMs,
        inboundSessionKey: consultation.inboundSessionKey,
        summary: consultation.summary ?? true,
        recentMessages: consultation.recentMessages ?? 10,
      },
      sessionScope: value.sessionScope ?? "per-contact",
      maxDurationSeconds,
    },
    realtimeProviderApiKey(realtime),
    transcription.apiKey,
  );
}
export function resolveWeChatCallsConfig(value: WeChatCallsConfig | undefined): ResolvedWeChatCallsConfig | undefined {
  if (!value) return undefined;
  if (
    !object(value) ||
    Object.keys(value).some((key) => !["voice", "video"].includes(key)) ||
    [value.voice, value.video].some((item) => item !== undefined && (!object(item) || (item.enabled !== undefined && typeof item.enabled !== "boolean")))
  )
    throw Error("Invalid calling configuration; use calls.voice.enabled and calls.video.enabled");
  const voice = voiceConfig(value.voice);
  const video = { enabled: value.video?.enabled === true };
  return voice || video.enabled ? { voice, video } : undefined;
}
const nameSchema = { type: "string", minLength: 1, maxLength: 200 };
const allowlistSchema = { type: "array", maxItems: 128, items: nameSchema };
export const callsConfigSchema = {
  type: "object",
  additionalProperties: false,
  description: "Independent voice and video permissions. Voice includes direct calls and separately configured conferences; both default off.",
  properties: {
    voice: {
      type: "object",
      additionalProperties: false,
      properties: {
        enabled: {
          type: "boolean",
          default: false,
          description:
            "Enable voice calling. Conferences require an exact group rule or an explicit wildcard group rule. Disabled voice calls are ignored without answering or declining.",
        },
        mode: {
          type: "string",
          enum: ["bidi", "agent"],
          default: "bidi",
          description:
            "bidi uses a realtime voice model (including Live); agent transcribes speech, runs the configured OpenClaw agent and speaks through OpenClaw TTS. Applies to direct calls and conferences.",
        },
        transcription: {
          type: "object",
          additionalProperties: false,
          properties: {
            provider: { ...nameSchema, default: "openai", description: "Registered realtime transcription provider for agent mode." },
            model: nameSchema,
            language: nameSchema,
            apiKey: { description: "Optional OpenClaw SecretRef or API-key string for the transcription provider. Omitted uses provider configuration." },
          },
        },
        inboundPolicy: { type: "string", enum: ["disabled", "allowlist"] },
        inboundAllowFrom: {
          ...allowlistSchema,
          description: "Direct-call caller IDs; an explicit '*' accepts any incoming caller. Admission does not grant owner consultation.",
        },
        outboundPolicy: { type: "string", enum: ["disabled", "allowlist"] },
        outboundAllowTo: allowlistSchema,
        outboundToolAllowFrom: allowlistSchema,
        conferences: {
          type: "object",
          additionalProperties: false,
          properties: {
            groups: {
              type: "object",
              maxProperties: 128,
              propertyNames: { type: "string", pattern: "^(?:\\*|.+@chatroom)$", maxLength: 200 },
              description:
                "Exact group IDs or '*'. An exact rule overrides the wildcard, including autoJoin=false. Wildcard auto-join requires autoJoinAllowFrom; use ['*'] to accept any inviter.",
              allOf: [
                {
                  if: { required: ["*"], properties: { "*": { required: ["autoJoin"], properties: { autoJoin: { const: true } } } } },
                  then: { properties: { "*": { required: ["autoJoinAllowFrom"] } } },
                },
              ],
              additionalProperties: {
                type: "object",
                additionalProperties: false,
                properties: {
                  autoJoin: {
                    type: "boolean",
                    default: false,
                    description:
                      "Join current authenticated invitations matching this group rule after voice preflight. No configured groups means no conference automation.",
                  },
                  autoJoinAllowFrom: {
                    ...allowlistSchema,
                    description:
                      "Conference inviter IDs; '*' accepts any inviter and an empty list disables auto-join. Required for wildcard-group auto-join. An exact group may omit this field to accept any inviter. The current inviter is rechecked before joining.",
                  },
                  toolPolicy: {
                    type: "string",
                    enum: ["none", "safe-read-only", "owner"],
                    default: "safe-read-only",
                    description:
                      "Conference consultation authority. Owner requires voice.toolPolicy=owner and an exact agent-wechat:GROUP_ID grant in commands.ownerAllowFrom. It trusts the whole group without attributing speech to a person; otherwise consultation stays read-only.",
                  },
                  ownerInviterToolPolicy: {
                    type: "string",
                    enum: ["none", "safe-read-only", "owner"],
                    description:
                      "Optional policy for calls whose authenticated inviter exactly matches an agent-wechat:CONTACT_ID owner grant. Otherwise toolPolicy applies. Owner also requires voice.toolPolicy=owner and an exact group owner grant. Applies to the whole call, including later participants; permissions can decrease but cannot increase during a call.",
                  },
                  sessionKey: {
                    type: "string",
                    pattern: CALL_SESSION_KEY_PATTERN,
                    maxLength: MAX_CALL_SESSION_KEY_LENGTH,
                    description:
                      "Optional consultation parent session of this voice agent for this group. Default sessions are isolated by account, group and authority.",
                  },
                },
              },
            },
          },
        },
        agentId: nameSchema,
        realtime: {
          type: "object",
          additionalProperties: false,
          properties: {
            provider: { ...nameSchema, description: "Use openai or google. Other providers fail preflight without fallback." },
            model: {
              ...nameSchema,
              description:
                "Speech model, such as gpt-realtime-2.1, the continuous gpt-live-1-codex or Google's gemini-4-live; omitted uses the selected provider's default.",
            },
            voice: { ...nameSchema, description: "Spoken voice; omitted uses the selected provider's default." },
            instructions: { type: "string", maxLength: 4000, description: "Additional conversation guidance; does not grant tool or account-owner authority." },
            agentContext: {
              type: "object",
              additionalProperties: false,
              properties: {
                enabled: {
                  type: "boolean",
                  default: false,
                  description:
                    "Use OpenClaw's shared voice context to send bounded IDENTITY.md, USER.md and SOUL.md excerpts for direct calls and conferences. Configured agent identity is used independently; normal agent/TTS turns already receive host context.",
                },
              },
            },
            recentContext: {
              type: "object",
              additionalProperties: false,
              properties: {
                enabled: {
                  type: "boolean",
                  default: false,
                  description:
                    "When a call starts, send the Realtime provider the summaries of the last few calls with this contact and the latest messages of your WeChat chat with them, so the voice model knows what you last talked about.",
                },
                maxMessages: { type: "integer", minimum: 1, maximum: 50, default: 10, description: "How many of the latest chat messages to include." },
              },
            },
            consultPolicy: {
              type: "string",
              enum: consultPolicies,
              default: "auto",
              description:
                "Guide when the voice model consults. Always can use a final caller utterance as the consultation question when the voice model does not consult. GPT-Live models do not support always.",
            },
            consultThinkingLevel: { type: "string", enum: consultThinkingLevels, description: "Thinking level for the regular OpenClaw consultation run." },
            consultFastMode: { type: "boolean", description: "Set fast mode for the regular OpenClaw consultation run when its model supports it." },
            fastContext: {
              type: "object",
              additionalProperties: false,
              description:
                "On the verified owner's direct calls, search the agent's indexed memory and session context before a consultation runs the agent. Matching snippets go straight back to the voice model and the agent does not run; the next consultation in the call runs the agent, so the voice model or the caller can ask again when the snippets do not answer or an action is needed. Other callers and conferences always run the agent. Applies to bidi mode.",
              properties: {
                enabled: { type: "boolean", default: false, description: "Search memory and session context before the owner's consultations." },
                timeoutMs: {
                  type: "integer",
                  minimum: 100,
                  maximum: 10000,
                  default: 800,
                  description: "How long the search may take before it counts as finding nothing.",
                },
                maxResults: { type: "integer", minimum: 1, maximum: 10, default: 3, description: "Most snippets returned to the voice model." },
                sources: {
                  type: "array",
                  minItems: 1,
                  uniqueItems: true,
                  items: { type: "string", enum: fastContextSources },
                  default: [...fastContextSources],
                  description: "Indexed sources to search. The active memory plugin decides which session transcripts this call's session may see.",
                },
                fallbackToConsult: {
                  type: "boolean",
                  default: false,
                  description: "Run the agent when the search finds nothing. When false, the voice model says it does not have that context handy.",
                },
              },
            },
            providers: {
              type: "object",
              additionalProperties: false,
              properties: {
                openai: {
                  type: "object",
                  additionalProperties: false,
                  properties: {
                    apiKey: {
                      description:
                        "Optional OpenClaw SecretRef or API-key string. Omitted uses the selected agent's OpenAI auth profile or Gateway environment.",
                    },
                  },
                },
                google: {
                  type: "object",
                  additionalProperties: false,
                  description: "Settings for the google provider (Gemini Live).",
                  properties: {
                    apiKey: {
                      description:
                        "Optional OpenClaw SecretRef or Gemini API-key string. Omitted uses models.providers.google.apiKey or GEMINI_API_KEY or GOOGLE_API_KEY in the Gateway environment.",
                    },
                  },
                },
              },
            },
          },
        },
        toolPolicy: {
          type: "string",
          enum: ["none", "safe-read-only", "owner"],
          description:
            "Owner uses the normal agent tool policy only for an exact agent-wechat entry in commands.ownerAllowFrom matching the connected voice peer. Other admitted peers get read-only consultation. Defaults to safe-read-only with session persistence, otherwise none.",
        },
        allowConsultSessionPersistence: {
          type: "boolean",
          default: false,
          description:
            "Required for consultation. OpenClaw creates separate agent sessions for calls which can persist. This adapter stores no recordings; with consultation.summary it keeps the last few call summaries for each contact.",
        },
        consultation: {
          type: "object",
          additionalProperties: false,
          properties: {
            timeoutMs: { type: "integer", minimum: 1000, maximum: 120000, default: 30000 },
            inboundSessionKey: {
              type: "string",
              pattern: CALL_SESSION_KEY_PATTERN,
              maxLength: MAX_CALL_SESSION_KEY_LENGTH,
              description:
                "Optional existing session of the selected agent to fork into a call's session when that session is first created by an admitted incoming call.",
            },
            summary: {
              type: "boolean",
              default: true,
              description:
                "After an answered call, give the call's transcript to the agent in the call's session and keep its short summary. The summary is also left as a note in your WeChat chat with the caller, and calls placed with the wechat_call tool report it to the session that placed them.",
            },
            recentMessages: {
              type: "integer",
              minimum: 0,
              maximum: 50,
              default: 10,
              description:
                "How many of the latest messages of your WeChat chat with the caller the call's first consultation gets as context; 0 turns this off.",
            },
          },
        },
        sessionScope: {
          type: "string",
          enum: callSessionScopes,
          default: "per-contact",
          description:
            "per-contact keeps one session for each contact, so the agent remembers earlier calls with them; per-call starts every call in a new session.",
        },
        maxDurationSeconds: {
          type: "integer",
          minimum: 30,
          maximum: 86400,
          default: 3600,
          description: "Longest call in seconds, from 30 to 86,400 (24 hours; default 3,600).",
        },
      },
    },
    video: {
      type: "object",
      additionalProperties: false,
      properties: {
        enabled: {
          type: "boolean",
          default: false,
          description:
            "Allow video independently of voice. Current video capability is unavailable; permission alone never answers a video call or routes it as voice.",
        },
      },
    },
  },
};
