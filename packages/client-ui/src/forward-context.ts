import { createContext, useContext } from "react";
import type { NativeMessage } from "@agent-wechat/shared";

export const ForwardContext = createContext<{
  enabled: boolean;
  downloadEnabled: boolean;
  recallEnabled?: boolean;
  selecting: boolean;
  selectedIds: ReadonlySet<string>;
  canSelect: (message: NativeMessage) => boolean;
  forwardOne: (message: NativeMessage) => void;
  forwardMany: (messages: readonly NativeMessage[]) => void;
  downloadMany: (messages: readonly NativeMessage[]) => void;
  startSelect: (message: NativeMessage) => void;
  startSelectMany: (messages: readonly NativeMessage[]) => void;
  toggleSelect: (message: NativeMessage) => void;
  toggleSelectMany: (messages: readonly NativeMessage[]) => void;
} | null>(null);

export const useForward = () => useContext(ForwardContext);
