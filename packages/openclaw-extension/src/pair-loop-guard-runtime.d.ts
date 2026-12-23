// The pinned SDK ships the runtime but excludes its declaration from npm.
declare module "openclaw/plugin-sdk/pair-loop-guard-runtime" {
  type Settings = { enabled: boolean; maxEventsPerWindow: number; windowMs: number; cooldownMs: number };
  export function resolvePairLoopGuardSettings(options: {
    defaultEnabled: boolean;
    defaultsConfig?: {enabled?: boolean; maxEventsPerWindow?: number; windowSeconds?: number; cooldownSeconds?: number};
  }): Settings;
  export function createPairLoopGuard(): {
    recordAndCheck(input: {
      scopeId: string; conversationId: string; senderId: string; receiverId: string; eventId: string; settings: Settings;
    }): { suppressed: boolean };
  };
}
