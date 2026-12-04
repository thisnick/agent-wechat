import { useEffect, useMemo, useRef, useState } from "react";
import type { MessageForwardMode, NativeMessage } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { canDownloadMessage, canSelectMessage, MAX_SELECTED_MESSAGES } from "./download-helpers.ts";
import { canForwardMessage, type ForwardAttempt } from "./forward-helpers.ts";

export type ForwardDialogState = {
  sourceThreadId: string;
  messages: NativeMessage[];
  initialMode: MessageForwardMode;
};

export type DownloadDialogState = {
  sourceThreadId: string;
  messages: NativeMessage[];
};

/**
 * Manages thread-scoped multi-select state plus the Forward and Download modals.
 */
export function useMessageSelection({
  connection,
  account,
  selectedThreadId,
  messages,
  forwardEnabled,
  downloadEnabled,
}: {
  connection: Connection;
  account: string | null;
  selectedThreadId: string | null;
  messages: NativeMessage[];
  forwardEnabled: boolean;
  downloadEnabled: boolean;
}) {
  const [selection, setSelection] = useState<{
    threadId: string;
    ids: string[];
  } | null>(null);
  const [forwardDialog, setForwardDialog] = useState<ForwardDialogState | null>(null);
  const [downloadDialog, setDownloadDialog] = useState<DownloadDialogState | null>(null);
  const forwardAttempts = useRef(new Map<string, ForwardAttempt>());

  const scopeRef = useRef({ account, connection });
  useEffect(() => {
    if (
      scopeRef.current.account === account &&
      scopeRef.current.connection === connection
    ) {
      return;
    }
    scopeRef.current = { account, connection };
    setSelection(null);
    setForwardDialog(null);
    setDownloadDialog(null);
    forwardAttempts.current.clear();
  }, [account, connection]);

  useEffect(() => {
    setSelection((current) =>
      current && current.threadId === selectedThreadId ? current : null,
    );
  }, [selectedThreadId]);

  const selectingForThread =
    !!selection && selection.threadId === selectedThreadId;
  const selectedIds = useMemo(
    () => new Set(selectingForThread ? selection.ids : []),
    [selectingForThread, selection],
  );
  const selectedMessages = useMemo(
    () =>
      selectingForThread
        ? messages.filter(
            (m) =>
              selectedIds.has(m.id) &&
              canSelectMessage(m, { forwardEnabled, downloadEnabled }),
          )
        : [],
    [selectingForThread, messages, selectedIds, forwardEnabled, downloadEnabled],
  );

  function canSelect(message: NativeMessage): boolean {
    return canSelectMessage(message, { forwardEnabled, downloadEnabled });
  }

  function startSelect(message: NativeMessage) {
    if (
      message.accountId !== account ||
      message.threadId !== selectedThreadId ||
      !canSelect(message)
    ) {
      return;
    }
    setSelection({ threadId: message.threadId, ids: [message.id] });
  }

  function toggleSelect(message: NativeMessage) {
    if (!canSelect(message)) return;
    setSelection((current) => {
      if (!current || current.threadId !== message.threadId) {
        return { threadId: message.threadId, ids: [message.id] };
      }
      if (current.ids.includes(message.id)) {
        return {
          ...current,
          ids: current.ids.filter((id) => id !== message.id),
        };
      }
      if (current.ids.length >= MAX_SELECTED_MESSAGES) return current;
      return { ...current, ids: [...current.ids, message.id] };
    });
  }

  function forwardOne(message: NativeMessage) {
    if (message.accountId !== account || !canForwardMessage(message)) return;
    setForwardDialog({
      sourceThreadId: message.threadId,
      messages: [message],
      initialMode: "separate",
    });
  }

  function downloadOne(message: NativeMessage) {
    if (message.accountId !== account || !canDownloadMessage(message)) return;
    setDownloadDialog({
      sourceThreadId: message.threadId,
      messages: [message],
    });
  }

  function openForward(mode: MessageForwardMode) {
    if (
      !selectedThreadId ||
      selectedMessages.length === 0 ||
      !selectedMessages.every(canForwardMessage)
    ) {
      return;
    }
    setForwardDialog({
      sourceThreadId: selectedThreadId,
      messages: selectedMessages,
      initialMode: mode,
    });
  }

  function openDownload() {
    if (
      !selectedThreadId ||
      selectedMessages.length === 0 ||
      !selectedMessages.every(canDownloadMessage)
    ) {
      return;
    }
    setDownloadDialog({
      sourceThreadId: selectedThreadId,
      messages: selectedMessages,
    });
  }

  return {
    selectingForThread,
    selectedIds,
    selectedMessages,
    forwardDialog,
    setForwardDialog,
    downloadDialog,
    setDownloadDialog,
    forwardAttempts,
    canSelect,
    startSelect,
    toggleSelect,
    forwardOne,
    downloadOne,
    openForward,
    openDownload,
    clearSelection: () => setSelection(null),
  };
}
