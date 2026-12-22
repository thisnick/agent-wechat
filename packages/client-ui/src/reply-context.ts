import { createContext, useContext } from "react";
import type { NativeMessage } from "@agent-wechat/shared";
import type { PartialQuoteDraft } from "./selection-quote.ts";

export const ReplyContext = createContext<{
  enabled: boolean;
  partialEnabled: boolean;
  reply: (message: NativeMessage, partial?: PartialQuoteDraft) => void;
} | null>(null);
export const useReply = () => useContext(ReplyContext);
