// Local type shims for OpenClaw plugin-sdk subpaths that ship runtime JS without .d.ts files.
declare module "openclaw/plugin-sdk/channel-targets" {
  export function buildChannelKeyCandidates(
    chatId: string,
    ...normalized: Array<string | null | undefined>
  ): string[];
  export function resolveChannelEntryMatchWithFallback<T>(params: {
    entries: Record<string, T>;
    keys: string[];
    wildcardKey?: string;
    normalizeKey?: (raw: string) => string | null | undefined;
  }): { entry?: T; wildcardEntry?: T };
}

declare module "openclaw/plugin-sdk/realtime-voice" {
  type OpenClawConfig = import("openclaw/plugin-sdk/core").OpenClawConfig;

  export type RealtimeVoiceAudioFormat = { encoding: string; sampleRateHz: number; channels: number };
  export type RealtimeVoiceAgentConsultToolPolicy = "safe-read-only" | "owner" | "none";
  export type RealtimeVoiceTool = {
    type?: "function";
    name: string;
    description?: string;
    parameters?: Record<string, unknown>;
  };
  export type RealtimeVoiceToolCallEvent = {
    itemId?: string;
    callId?: string;
    name: string;
    args: unknown;
  };
  export type RealtimeVoiceProviderCapabilities = {
    inputAudioFormats?: RealtimeVoiceAudioFormat[];
    outputAudioFormats?: RealtimeVoiceAudioFormat[];
    supportsBargeIn?: boolean;
    handlesInputAudioBargeIn?: boolean;
    supportsToolCalls?: boolean;
    handlesAgentConsult?: boolean;
  };
  export type RealtimeVoiceProviderLike = {
    id: string;
    aliases?: string[];
    defaultModel?: string;
    createBridge?: (...args: never[]) => unknown;
  };
  export type ResolveConfiguredRealtimeVoiceProviderParams = {
    cfg?: OpenClawConfig;
    cfgForResolve?: OpenClawConfig;
    configuredProviderId?: string;
    providerConfigs?: Record<string, Record<string, unknown>>;
    providerConfigOverrides?: Record<string, unknown>;
    agentId?: string;
    surface?: string;
    defaultModel?: string;
    useProviderDefaultModel?: boolean;
    autoRespondToAudio?: boolean;
    requiredCapabilities?: unknown;
    clientControl?: unknown;
    providers?: RealtimeVoiceProviderLike[];
    isProviderAvailable?: (provider: RealtimeVoiceProviderLike) => boolean;
    assertProviderAvailable?: (provider: RealtimeVoiceProviderLike) => void;
    noRegisteredProviderMessage?: string;
  };
  export type ResolvedRealtimeVoiceProvider = {
    provider: RealtimeVoiceProviderLike;
    providerConfig: Record<string, unknown>;
    capabilities?: RealtimeVoiceProviderCapabilities;
  };
  export type RealtimeVoiceBridgeSession = {
    connect(): Promise<void>;
    sendAudio(audio: Buffer): void;
    setMediaTimestamp(ms: number): void;
    close(): void | Promise<void>;
    handleBargeIn?(options?: { force?: boolean; audioPlaybackActive?: boolean }): void;
    submitToolResult?(id: string, result: unknown, options?: { suppressResponse?: boolean }): void | Promise<void>;
    sendUserMessage?(text: string): void;
    bridge?: { outputAudioMode?: string; isConnected?: () => boolean; supportsToolResultSuppression?: boolean };
  };
  export type RealtimeVoiceBridgeSessionParams = Record<string, unknown> & {
    cfg?: unknown;
    agentId?: string;
    provider: RealtimeVoiceProviderLike;
    providerConfig: Record<string, unknown>;
    capabilities?: RealtimeVoiceProviderCapabilities;
    audioFormat?: RealtimeVoiceAudioFormat;
    autoRespondToAudio?: boolean;
    interruptResponseOnInputAudio?: boolean;
    instructions?: string;
    tools?: RealtimeVoiceTool[];
    triggerGreetingOnReady?: boolean;
    markStrategy?: "transport" | "ack-immediately" | "ignore";
    audioSink: {
      isOpen?: () => boolean;
      sendAudio: (audio: Buffer, metadata?: { itemId?: string }) => void;
      clearAudio?: (reason?: string) => void;
      getPlaybackState?: () => Array<{ itemId: string; audioEndMs: number }>;
    };
    onResponseDone?: (outcome?: unknown) => void;
    onReady?: (session?: unknown) => void;
    onClose?: (reason?: unknown) => void;
    onError?: (error?: unknown) => void;
    onEvent?: (event: { direction: string; type: string }) => void;
    onTranscript?: (role: string, text: string, isFinal: boolean, meta?: { textMode?: string }) => void;
    runAgentConsult?: (request: { prompt: string; signal?: AbortSignal }) => Promise<{ text: string; alreadyDelivered?: true }>;
    onToolCall?: (event: RealtimeVoiceToolCallEvent) => void | Promise<void>;
  };

  export const REALTIME_VOICE_AGENT_CONSULT_TOOL_NAME: string;
  export function resolveConfiguredRealtimeVoiceProviderAsync(
    params: ResolveConfiguredRealtimeVoiceProviderParams,
  ): Promise<ResolvedRealtimeVoiceProvider>;
  /** @deprecated Final compatibility day: 2026-12-31. Fallback only for OpenClaw 2026.10.9. */
  export function resolveConfiguredRealtimeVoiceProvider(
    params: ResolveConfiguredRealtimeVoiceProviderParams,
  ): ResolvedRealtimeVoiceProvider;
  export function createRealtimeVoiceBridgeSession(params: RealtimeVoiceBridgeSessionParams): RealtimeVoiceBridgeSession;
  export function resolveRealtimeVoiceAgentConsultTools(policy: RealtimeVoiceAgentConsultToolPolicy): RealtimeVoiceTool[];
  export function resolveRealtimeVoiceAgentConsultToolsAllow(policy: RealtimeVoiceAgentConsultToolPolicy): string[] | undefined;
  export function buildRealtimeVoiceAgentConsultPolicyInstructions(params: {
    toolPolicy: RealtimeVoiceAgentConsultToolPolicy;
    consultPolicy?: string;
  }): string;
  export function buildRealtimeVoiceSpeakExactMessage(params: { surfaceLabel: string; text: string }): string;
  export function resolveRealtimeVoiceFastContextConsult(params: {
    cfg: OpenClawConfig;
    agentId: string;
    sessionKey: string;
    config: unknown;
    args: { question: string };
    logger: Record<string, unknown>;
    labels: { audienceLabel: string; contextName: string };
    liveness: { signal: AbortSignal; assertCurrent: () => void };
  }): Promise<{ handled?: boolean; result?: { text?: string } } | undefined>;
  export function createRealtimeVoiceForcedConsultCoordinator(): {
    prepare(question: string): { id: string; question: string } | undefined;
    schedule(handle: { id: string; question: string }, delayMs: number, run: (handle: { id: string; question: string }) => void): void;
    clearPending(): void;
    recordNativeConsult(
      args: { question: string },
      callId?: string,
    ): {
      kind: "none" | "pending" | "in_flight" | "already_delivered";
      handle?: { id: string; question: string };
    };
    hasRecentNativeConsult(question: string): boolean;
    markStarted(handle: { id: string; question: string }): void;
    markDelivered(handle: { id: string; question: string }): void;
    remove(handle: { id: string; question: string }): void;
    clear(): void;
  };
  export function classifySkippableRealtimeVoiceConsultTranscript(text: string): string | undefined;
  export function convertPcmToMulaw8k(audio: Buffer, sampleRateHz: number): Buffer;
  export function createSpeechThresholdGate(options: Record<string, unknown>): {
    accept(stats: unknown, handlers: { onTrigger: () => boolean }): void;
  };
  export function readPcm16AudioStats(audio: Buffer): unknown;
}

declare module "openclaw/plugin-sdk/realtime-voice-provider" {
  export function createStreamingPcmResampler(
    inputRate: number,
    outputRate: number,
  ): { process(chunk: Buffer): Buffer; flush(): Buffer };
}
