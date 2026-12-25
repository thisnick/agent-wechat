import type { NativeMessage, RecallTarget } from "@agent-wechat/shared";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import {
  batchRecallAttemptKey,
  classifyRecallOperation,
  isRecallOperationEnded,
  parseBatchRecallError,
  shouldResetBatchRecallKey,
  type BatchRecallAttempt,
  type BatchRecallRowStatus,
} from "./batch-recall-helpers.ts";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { forwardMessagePreviewText } from "./forward-helpers.ts";
import { t } from "./i18n.ts";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { pause } from "./session.ts";

const POLL_INTERVAL_MS = 700;
const MAX_POLL_ROUNDS = 45;

function rowPillClass(state: BatchRecallRowStatus["state"]): string {
  switch (state) {
    case "succeeded":
      return "recall-batch-pill is-ok";
    case "needs_review":
      return "recall-batch-pill is-warn";
    case "not_submitted":
      return "recall-batch-pill is-neutral";
    case "expired":
    case "failed":
      return "recall-batch-pill is-err";
    default:
      return "recall-batch-pill is-pending";
  }
}

function rowPillText(state: BatchRecallRowStatus["state"]): string {
  switch (state) {
    case "succeeded":
      return t("batchRecall.statusRecalled");
    case "needs_review":
      return t("batchRecall.statusCheck");
    case "not_submitted":
      return t("batchRecall.notSubmitted");
    case "expired":
      return t("batchRecall.statusExpired");
    case "failed":
      return t("batchRecall.statusFailed");
    default:
      return t("batchRecall.statusPending");
  }
}

/** Confirmation, progress, and per-message outcome dialog for batch recall (#1413). */
export function BatchRecallDialog({
  connection,
  accountId,
  sourceThreadId,
  messages,
  attempts,
  onClose,
  onCompleted,
}: {
  connection: Connection;
  accountId: string;
  sourceThreadId: string;
  messages: NativeMessage[];
  attempts?: Map<string, BatchRecallAttempt>;
  onClose: () => void;
  onCompleted: () => void;
}) {
  const titleId = useId();
  const cancelBtnRef = useRef<HTMLButtonElement>(null);
  const localAttempts = useRef(new Map<string, BatchRecallAttempt>());
  const storeAttempts = attempts ?? localAttempts.current;
  const targets = useMemo<RecallTarget[]>(
    () =>
      messages
        .filter((m): m is NativeMessage & { serverId: string } => typeof m.serverId === "string" && m.serverId.length > 0)
        .map((m) => ({ messageId: m.id, serverId: m.serverId })),
    [messages],
  );
  const attemptId = useMemo(() => batchRecallAttemptKey(accountId, sourceThreadId, targets), [accountId, sourceThreadId, targets]);

  const [phase, setPhase] = useState<"confirm" | "running" | "done">("confirm");
  const [rows, setRows] = useState<BatchRecallRowStatus[] | null>(null);
  const [error, setError] = useState("");
  const [uncertain, setUncertain] = useState(false);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    return () => {
      abortRef.current?.abort();
    };
  }, []);

  const previewById = useMemo(() => {
    const map = new Map<string, string>();
    for (const msg of messages) map.set(msg.id, forwardMessagePreviewText(msg));
    return map;
  }, [messages]);

  async function pollOperations(operationIds: string[], signal: AbortSignal): Promise<BatchRecallRowStatus[]> {
    const latest = new Map<number, BatchRecallRowStatus>();
    for (let i = 0; i < targets.length; i += 1) {
      latest.set(i, {
        messageId: targets[i].messageId,
        serverId: targets[i].serverId,
        operationId: operationIds[i],
        state: "pending",
      });
    }
    setRows([...latest.values()]);

    for (let round = 0; round < MAX_POLL_ROUNDS; round += 1) {
      const pendingIndices = [...latest.entries()].filter(([, row]) => row.state === "pending" && Boolean(row.operationId)).map(([idx]) => idx);
      if (pendingIndices.length === 0) break;

      const fetched = await Promise.all(
        pendingIndices.map(async (idx) => {
          const row = latest.get(idx);
          const opId = row?.operationId;
          if (!row || !opId) return { idx, op: null, failed: true };
          try {
            const op = await connection.session.client.operation(accountId, opId, signal);
            const validIdentity = op.accountId === accountId && op.kind === "message_recall" && op.id === opId;
            return { idx, op: validIdentity ? op : null, failed: !validIdentity };
          } catch (err) {
            if (signal.aborted) throw err;
            return { idx, op: null, failed: true };
          }
        }),
      );
      if (signal.aborted) return [...latest.values()];

      let anyStillPending = false;
      for (const item of fetched) {
        const target = targets[item.idx];
        const opId = operationIds[item.idx];
        if (item.failed || !item.op) {
          latest.set(item.idx, {
            messageId: target.messageId,
            serverId: target.serverId,
            operationId: opId,
            state: "needs_review",
            detail: t("batchRecall.statusUncertainDetail"),
          });
          continue;
        }
        const classified = classifyRecallOperation(target.messageId, target.serverId, item.op);
        latest.set(item.idx, classified);
        if (!isRecallOperationEnded(item.op)) anyStillPending = true;
      }
      setRows([...latest.values()]);
      if (!anyStillPending) break;
      if (round < MAX_POLL_ROUNDS - 1) await pause(POLL_INTERVAL_MS, signal);
    }

    // Any operation still pending after the poll budget becomes needs_review so the user can check again.
    for (const [idx, row] of latest) {
      if (row.state === "pending") {
        latest.set(idx, { ...row, state: "needs_review", detail: t("batchRecall.statusUncertainDetail") });
      }
    }
    const finalRows = [...latest.values()];
    setRows(finalRows);
    return finalRows;
  }

  async function runRecall() {
    if (targets.length === 0 || phase === "running") return;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setPhase("running");
    setError("");
    setUncertain(false);

    let attempt = storeAttempts.get(attemptId);
    if (!attempt) {
      attempt = { key: crypto.randomUUID() };
      storeAttempts.set(attemptId, attempt);
    }
    try {
      let operationIds = attempt.operationIds;
      if (!operationIds?.length) {
        // Resubmitting after an uncertain POST reuses the exact same Idempotency-Key so the daemon returns the original batch if admitted.
        const batch = await connection.session.client.recallMessages(accountId, targets, attempt.key, controller.signal);
        operationIds = batch.items.map((op) => op.id);
        attempt.operationIds = operationIds;
      }
      const settled = await pollOperations(operationIds, controller.signal);
      if (controller.signal.aborted) return;

      const allSucceeded = settled.every((row) => row.state === "succeeded");
      const anyUncertain = settled.some((row) => row.state === "needs_review");
      const anySucceeded = settled.some((row) => row.state === "succeeded");

      if (anySucceeded) {
        void connection.session.refresh().catch(() => {});
      }
      if (allSucceeded) {
        storeAttempts.delete(attemptId);
        onClose();
        onCompleted();
        return;
      }
      if (!anyUncertain) {
        storeAttempts.delete(attemptId);
      }
      setUncertain(anyUncertain);
      setPhase("done");
    } catch (err) {
      if (controller.signal.aborted) return;
      if (shouldResetBatchRecallKey(err, Boolean(attempt.operationIds?.length))) {
        storeAttempts.delete(attemptId);
      }
      const parsed = parseBatchRecallError(err);
      setError(parsed.summary);
      setUncertain(parsed.uncertain);
      if (parsed.expiredByMessageId.size > 0) {
        setRows(
          targets.map((target) => {
            const detail = parsed.expiredByMessageId.get(target.messageId);
            return detail
              ? { messageId: target.messageId, serverId: target.serverId, state: "expired", detail }
              : { messageId: target.messageId, serverId: target.serverId, state: "not_submitted" };
          }),
        );
      }
      setPhase("done");
    }
  }

  const count = targets.length;
  const recalledCount = rows ? rows.filter((row) => row.state === "succeeded").length : 0;
  const hasNeedsReview = Boolean(rows?.some((row) => row.state === "needs_review") || uncertain);

  let title: string;
  if (phase === "confirm") {
    title = count === 1 ? t("batchRecall.confirmTitleSingle") : t("batchRecall.confirmTitle", { count });
  } else if (phase === "running") {
    title = t("batchRecall.recallingTitle", { count });
  } else if (rows && recalledCount > 0) {
    title = t("batchRecall.partialTitle", { recalled: recalledCount, total: count });
  } else if (hasNeedsReview) {
    title = t("batchRecall.uncertainTitle");
  } else {
    title = t("batchRecall.failedTitle");
  }

  let subtitle: string;
  if (phase === "confirm") {
    subtitle = t("batchRecall.confirmSubtitle");
  } else if (phase === "running") {
    subtitle = t("batchRecall.runningSubtitle");
  } else if (error) {
    subtitle = error;
  } else if (hasNeedsReview) {
    subtitle = t("batchRecall.partialUncertainSubtitle");
  } else {
    subtitle = t("batchRecall.partialFailedSubtitle");
  }

  const busy = phase === "running";

  return (
    <Dialog
      className="batch-recall-dialog"
      size="sm"
      labelledBy={titleId}
      busy={busy}
      closeDisabled={busy}
      closeOnBackdrop={false}
      initialFocusRef={cancelBtnRef}
      onClose={onClose}
    >
      <ModalHeader title={title} titleId={titleId} onClose={onClose} closeLabel={t("contactsUi.close")} closeDisabled={busy} />

      <p className={`recall-batch-sub${phase === "done" && (error || hasNeedsReview) ? " is-alert" : ""}`} role={phase === "done" ? "status" : undefined}>
        {subtitle}
      </p>

      <div className="recall-batch-list">
        {targets.map((target, index) => {
          const row = rows?.[index];
          const text = previewById.get(target.messageId) ?? "";
          return (
            <div key={target.messageId} className="recall-batch-row">
              <div className="recall-batch-row-copy">
                <span className="recall-batch-row-text">{emojiText(text)}</span>
                {row?.detail && <small className="recall-batch-row-detail">{row.detail}</small>}
              </div>
              {row && (
                <span className={rowPillClass(row.state)}>
                  {row.state === "pending" && <Spinner size="xs" />}
                  {rowPillText(row.state)}
                </span>
              )}
            </div>
          );
        })}
      </div>

      <div className="recall-batch-foot">
        {phase === "confirm" ? (
          <>
            <button ref={cancelBtnRef} type="button" className="secondary" onClick={onClose}>
              {t("contactsUi.cancel")}
            </button>
            <button type="button" className="recall-confirm-danger-btn" onClick={() => void runRecall()}>
              {count === 1 ? t("batchRecall.confirmButtonSingle") : t("batchRecall.confirmButton", { count })}
            </button>
          </>
        ) : phase === "running" ? (
          <div className="recall-batch-working" role="status">
            <Spinner size="xs" tone="accent" />
            <span>{t("batchRecall.working")}</span>
          </div>
        ) : (
          <>
            {hasNeedsReview && (
              <button type="button" className="secondary" onClick={() => void runRecall()}>
                {t("batchRecall.checkStatus")}
              </button>
            )}
            <button
              type="button"
              className="primary"
              onClick={() => {
                onClose();
                if (recalledCount > 0) onCompleted();
              }}
            >
              {t("batchRecall.done")}
            </button>
          </>
        )}
      </div>
    </Dialog>
  );
}
