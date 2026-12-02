import { createContext, useContext } from "react";
import type { NativeMessage } from "@agent-wechat/shared";

export const ForwardContext = createContext<{
  enabled: boolean;
  selecting: boolean;
  selectedIds: ReadonlySet<string>;
  forwardOne: (message: NativeMessage) => void;
  startSelect: (message: NativeMessage) => void;
  toggleSelect: (message: NativeMessage) => void;
} | null>(null);

export const useForward = () => useContext(ForwardContext);
