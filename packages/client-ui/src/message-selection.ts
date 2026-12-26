import { useEffect, useMemo, useRef, useState } from "react";
import type { MessageForwardMode, NativeMessage } from "@agent-wechat/shared";
import type { BatchRecallAttempt } from "./batch-recall-helpers.ts";
import { canBatchRecallSelection } from "./batch-recall-helpers.ts";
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

export type BatchRecallDialogState = {
  sourceThreadId: string;
  messages: NativeMessage[];
};

/**
 * Manages thread-scoped multi-select state plus the Forward, Download, and Batch Recall modals.
 */
export function useMessageSelection({
  connection,
  account,
  selectedThreadId,
  messages,
  forwardEnabled,
  downloadEnabled,
  recallEnabled = false,
}: {
  connection: Connection;
  account: string | null;
  selectedThreadId: string | null;
  messages: NativeMessage[];
  forwardEnabled: boolean;
  downloadEnabled: boolean;
  recallEnabled?: boolean;
}) {
  const [selection, setSelection] = useState<{
    threadId: string;
    ids: string[];
  } | null>(null);
  const [forwardDialog, setForwardDialog] = useState<ForwardDialogState | null>(null);
  const [downloadDialog, setDownloadDialog] = useState<DownloadDialogState | null>(null);
  const [batchRecallDialog, setBatchRecallDialog] = useState<BatchRecallDialogState | null>(null);
  const forwardAttempts = useRef(new Map<string, ForwardAttempt>());
  const batchRecallAttempts = useRef(new Map<string, BatchRecallAttempt>());

  const scopeRef = useRef({ account, connection });
  useEffect(() => {
    if (scopeRef.current.account === account && scopeRef.current.connection === connection) {
      return;
    }
    scopeRef.current = { account, connection };
    setSelection(null);
    setForwardDialog(null);
    setDownloadDialog(null);
    setBatchRecallDialog(null);
    forwardAttempts.current.clear();
    batchRecallAttempts.current.clear();
  }, [account, connection]);

  useEffect(() => {
    setSelection((current) => (current && current.threadId === selectedThreadId ? current : null));
  }, [selectedThreadId]);

  const selectingForThread = !!selection && selection.threadId === selectedThreadId;
  const selectedIds = useMemo(() => new Set(selectingForThread ? selection.ids : []), [selectingForThread, selection]);
  const selectedMessages = useMemo(
    () => (selectingForThread ? messages.filter((m) => selectedIds.has(m.id) && canSelectMessage(m, { forwardEnabled, downloadEnabled, recallEnabled })) : []),
    [selectingForThread, messages, selectedIds, forwardEnabled, downloadEnabled, recallEnabled],
  );

  function canSelect(message: NativeMessage): boolean {
    return canSelectMessage(message, { forwardEnabled, downloadEnabled, recallEnabled });
  }

  function startSelect(message: NativeMessage) {
    if (message.accountId !== account || message.threadId !== selectedThreadId || !canSelect(message)) {
      return;
    }
    setSelection({ threadId: message.threadId, ids: [message.id] });
  }

  function startSelectMany(targets: readonly NativeMessage[]) {
    if (!selectedThreadId) return;
    const ids = targets
      .filter((message) => message.accountId === account && message.threadId === selectedThreadId && canSelect(message))
      .slice(0, MAX_SELECTED_MESSAGES)
      .map((message) => message.id);
    if (ids.length === 0) return;
    setSelection({ threadId: selectedThreadId, ids });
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

  function toggleSelectMany(targets: readonly NativeMessage[]) {
    if (!selectedThreadId) return;
    const selectable = targets.filter((message) => message.accountId === account && message.threadId === selectedThreadId && canSelect(message));
    if (selectable.length === 0) return;
    setSelection((current) => {
      const existing = current && current.threadId === selectedThreadId ? current.ids : [];
      const existingSet = new Set(existing);
      const allSelected = selectable.every((message) => existingSet.has(message.id));
      if (allSelected) {
        const drop = new Set(selectable.map((message) => message.id));
        return { threadId: selectedThreadId, ids: existing.filter((id) => !drop.has(id)) };
      }
      const next = [...existing];
      for (const message of selectable) {
        if (existingSet.has(message.id)) continue;
        if (next.length >= MAX_SELECTED_MESSAGES) break;
        next.push(message.id);
      }
      return { threadId: selectedThreadId, ids: next };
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

  function forwardMany(targets: readonly NativeMessage[]) {
    if (!selectedThreadId) return;
    const forwardable = targets.filter((message) => message.accountId === account && message.threadId === selectedThreadId && canForwardMessage(message));
    if (forwardable.length === 0) return;
    setForwardDialog({
      sourceThreadId: selectedThreadId,
      messages: forwardable,
      initialMode: "separate",
    });
  }

  function downloadMany(targets: readonly NativeMessage[]) {
    if (!selectedThreadId) return;
    const downloadable = targets.filter((message) => message.accountId === account && message.threadId === selectedThreadId && canDownloadMessage(message));
    if (downloadable.length === 0) return;
    setDownloadDialog({
      sourceThreadId: selectedThreadId,
      messages: downloadable,
    });
  }

  function openForward(mode: MessageForwardMode) {
    if (!selectedThreadId || selectedMessages.length === 0 || !selectedMessages.every(canForwardMessage)) {
      return;
    }
    setForwardDialog({
      sourceThreadId: selectedThreadId,
      messages: selectedMessages,
      initialMode: mode,
    });
  }

  function openDownload() {
    if (!selectedThreadId || selectedMessages.length === 0 || !selectedMessages.every(canDownloadMessage)) {
      return;
    }
    setDownloadDialog({
      sourceThreadId: selectedThreadId,
      messages: selectedMessages,
    });
  }

  function openBatchRecall() {
    if (!selectedThreadId || !recallEnabled || !canBatchRecallSelection(selectedMessages)) {
      return;
    }
    setBatchRecallDialog({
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
    batchRecallDialog,
    setBatchRecallDialog,
    forwardAttempts,
    batchRecallAttempts,
    canSelect,
    startSelect,
    startSelectMany,
    toggleSelect,
    toggleSelectMany,
    forwardOne,
    forwardMany,
    downloadMany,
    openForward,
    openDownload,
    openBatchRecall,
    clearSelection: () => setSelection(null),
  };
}
