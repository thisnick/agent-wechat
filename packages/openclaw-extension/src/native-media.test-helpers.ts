// Account, message and asset fixtures shared by the native-media*.test.ts files.
import { createHash } from "node:crypto";
import type { NativeMessage, MediaAsset } from "@agent-wechat/shared";
import { resolveWeChatAccount } from "./types.ts";

export const account = resolveWeChatAccount({
  channels: {
    "agent-wechat": {
      backend: "native",
      native: { mode: "external", accountId: "a", endpoint: "http://127.0.0.1:6174", token: "synthetic-native-token-".repeat(3), consumerStateDir: "/unused" },
    },
  },
})!;
export const message = { id: "m", accountId: "a", threadId: "u", type: 3 } as NativeMessage;
export const bytes = new Uint8Array([71, 73, 70, 56, 57, 97, 1, 2, 3]);
export const hash = createHash("sha256").update(bytes).digest("hex");
export function asset(overrides: Partial<MediaAsset> = {}): MediaAsset {
  return {
    id: "asset",
    accountId: "a",
    messageId: "m",
    kind: "image",
    variant: "original",
    actualVariant: "original",
    state: "available",
    contentType: "image/gif",
    byteLength: bytes.length,
    sha256: hash,
    filename: "animated.gif",
    expiresAt: null,
    reason: null,
    retryable: false,
    jobId: null,
    contentUrl: null,
    animationFrames: 4,
    officialWriteback: "pending",
    ...overrides,
  };
}
