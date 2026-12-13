// Inspecting and opening one ordinary red packet in the dialog. The daemon talks to WeChat and
// saves settled status in the profile; this tracks in-flight requests so late answers never
// overwrite newer state, and never retries POST /open automatically.
import {
  NativeApiError,
  type NativeWeChatClient,
  type RedPacketDetail,
  type RedPacketOpenResult,
  type RedPacketQuery,
  type RedPacketView,
} from "@agent-wechat/shared";
import { messageTime } from "./message-time.ts";

/** Why inspecting or opening a red packet failed before WeChat returned a structured result. */
export type RedPacketProblem = "not_eligible" | "unavailable" | "signed_out" | "offline" | "failed";

/** Classify a daemon error for the red packet dialog. */
export function classifyRedPacketError(error: unknown): RedPacketProblem {
  if (!(error instanceof NativeApiError)) return "failed";
  switch (error.code) {
    case "red_packet_target_unavailable":
      return "not_eligible";
    case "red_packet_status_unavailable":
      return "unavailable";
    case "auth_required":
      return "signed_out";
    case "media_disconnected":
      return "offline";
    default:
      return error.status === 503 ? "offline" : "failed";
  }
}

/** Format an integer amount in fen (1/100 yuan) as `¥0.01`. */
export function formatFen(amountCents: number): string {
  const safe = Number.isFinite(amountCents) ? Math.trunc(amountCents) : 0;
  const sign = safe < 0 ? "-" : "";
  const abs = Math.abs(safe);
  const yuan = Math.floor(abs / 100);
  const fen = String(abs % 100).padStart(2, "0");
  return `${sign}¥${yuan}.${fen}`;
}

/** Format a claim record timestamp, converting Unix epoch seconds to local HH:MM while keeping already-formatted strings intact. */
export function formatClaimTime(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return "";
  return /^\d+$/.test(trimmed) ? messageTime(trimmed) : trimmed;
}

/** Whether retrying a failed inspect request can help. */
export const canRetryRedPacket = (problem: RedPacketProblem): boolean => problem !== "not_eligible" && problem !== "signed_out";

export type RedPacketClient = Pick<NativeWeChatClient, "redPacket" | "openRedPacket">;

export type RedPacketTarget = {
  accountId: string;
  messageId: string;
};

/** Whether a failed POST /open error is a definitive daemon refusal before `openwxhb` was handed to WeChat. */
function isPreSendOpenError(error: unknown): boolean {
  if (!(error instanceof NativeApiError)) return false;
  switch (error.code) {
    case "red_packet_target_unavailable":
    case "red_packet_status_unavailable":
    case "auth_required":
    case "media_disconnected":
    case "invalid_request":
    case "service_stopping":
      return true;
    default:
      return false;
  }
}

export type RedPacketState =
  | { status: "loading" }
  | { status: "failed"; problem: RedPacketProblem }
  | {
      status: "ready";
      view: RedPacketView;
      viewingDetail: boolean;
      opening: boolean;
      loadingDetail: boolean;
      loadingMore: boolean;
      openResult?: RedPacketOpenResult;
      actionError?: RedPacketProblem;
    };

function mergeDetailPage(previous: RedPacketDetail | undefined, next: RedPacketDetail): RedPacketDetail {
  if (!previous) return next;
  return {
    ...next,
    amountCents: next.amountCents || previous.amountCents,
    receivedCount: next.receivedCount || previous.receivedCount,
    receivedAmountCents: next.receivedAmountCents || previous.receivedAmountCents,
    totalCount: next.totalCount || previous.totalCount,
    totalAmountCents: next.totalAmountCents || previous.totalAmountCents,
    headTitle: next.headTitle || previous.headTitle,
    changeWording: next.changeWording || previous.changeWording,
    records: [...previous.records, ...next.records],
  };
}

function mergeOpenIntoView(view: RedPacketView, result: RedPacketOpenResult): RedPacketView {
  const status = result.redPacketStatus ?? view.redPacketStatus;
  const settled = result.outcome === "done" || result.outcome === "settled";
  return {
    ...view,
    kind: result.kind ?? view.kind,
    redPacketStatus: status,
    canOpen: settled || result.outcome === "unknown" ? false : view.canOpen,
    canViewDetails: view.canViewDetails || Boolean(result.detail) || result.outcome === "done",
    senderName: result.senderName ?? view.senderName,
    senderUsername: result.senderUsername ?? view.senderUsername,
    wishing: result.wishing ?? view.wishing,
    statusMessage: result.statusMessage ?? view.statusMessage,
    detail: result.detail ?? view.detail,
  };
}

export class RedPacketViewer {
  private readonly client: RedPacketClient;
  private readonly target: RedPacketTarget;
  private readonly listeners = new Set<() => void>();
  private state: RedPacketState = { status: "loading" };
  private generation = 0;
  private controller: AbortController | null = null;
  private closed = false;

  constructor(client: RedPacketClient, target: RedPacketTarget) {
    this.client = client;
    this.target = target;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  snapshot = (): RedPacketState => this.state;

  private emit(next: RedPacketState): void {
    if (this.closed) return;
    this.state = next;
    for (const listener of this.listeners) listener();
  }

  /** Inspect cover status (or refresh after an uncertain open). Moves no money. */
  load(query: RedPacketQuery = {}): void {
    this.controller?.abort();
    const controller = new AbortController();
    this.controller = controller;
    const gen = ++this.generation;
    this.emit({ status: "loading" });
    void this.client
      .redPacket(this.target.accountId, this.target.messageId, query, controller.signal)
      .then((view) => {
        if (this.closed || gen !== this.generation) return;
        this.emit({
          status: "ready",
          view,
          viewingDetail: Boolean(view.detail),
          opening: false,
          loadingDetail: false,
          loadingMore: false,
        });
      })
      .catch((error: unknown) => {
        if (this.closed || gen !== this.generation || controller.signal.aborted) return;
        this.emit({ status: "failed", problem: classifyRedPacketError(error) });
      });
  }

  /** Return from the receipt detail view back to the cover while the packet can still be opened. */
  showCover(): void {
    if (this.state.status !== "ready" || this.state.opening || !this.state.viewingDetail) return;
    this.emit({ ...this.state, viewingDetail: false, actionError: undefined });
  }

  /** Attempt to open the red packet once. Never retries automatically. */
  open(): void {
    if (this.state.status !== "ready" || this.state.opening || !this.state.view.canOpen) return;
    this.controller?.abort();
    this.controller = null;
    const gen = ++this.generation;
    this.emit({
      ...this.state,
      opening: true,
      loadingDetail: false,
      loadingMore: false,
      actionError: undefined,
      openResult: undefined,
    });
    void this.client
      .openRedPacket(this.target.accountId, this.target.messageId)
      .then((result) => {
        if (this.closed || gen !== this.generation || this.state.status !== "ready") return;
        const merged = mergeOpenIntoView(this.state.view, result);
        const showDetail = Boolean(merged.detail) && result.outcome !== "refused" && result.outcome !== "unknown";
        this.emit({
          ...this.state,
          view: merged,
          viewingDetail: showDetail,
          opening: false,
          openResult: result,
          actionError: undefined,
        });
      })
      .catch((error: unknown) => {
        if (this.closed || gen !== this.generation || this.state.status !== "ready") return;
        if (isPreSendOpenError(error)) {
          this.emit({
            ...this.state,
            viewingDetail: false,
            opening: false,
            actionError: classifyRedPacketError(error),
          });
          return;
        }
        // Client-side timeout, dropped connection, or non-API 5xx after POST /open
        // was sent: the daemon may already have sent `openwxhb`. Show the
        // unknown-outcome notice with Refresh status and hide Open until refreshed.
        this.emit({
          ...this.state,
          view: { ...this.state.view, canOpen: false },
          viewingDetail: false,
          opening: false,
          openResult: {
            messageId: this.target.messageId,
            outcome: "unknown",
            sent: true,
          },
          actionError: undefined,
        });
      });
  }

  /** Load receipt details directly from the cover view. */
  loadDetail(): void {
    if (this.state.status !== "ready" || this.state.opening || this.state.loadingDetail) return;
    this.controller?.abort();
    const controller = new AbortController();
    this.controller = controller;
    const gen = ++this.generation;
    this.emit({ ...this.state, loadingDetail: true, actionError: undefined });
    void this.client
      .redPacket(this.target.accountId, this.target.messageId, { detail: true }, controller.signal)
      .then((view) => {
        if (this.closed || gen !== this.generation || this.state.status !== "ready") return;
        const current = this.state.view;
        const settled = view.redPacketStatus === "opened" || view.redPacketStatus === "all_opened" || view.redPacketStatus === "expired";
        this.emit({
          ...this.state,
          view: {
            ...current,
            ...view,
            kind: view.kind === "direct" && current.kind !== "direct" ? current.kind : view.kind,
            redPacketStatus: view.redPacketStatus === "unknown" ? current.redPacketStatus : view.redPacketStatus,
            canOpen: current.canOpen && !settled,
            isSender: view.isSender || current.isSender,
            canViewDetails: view.canViewDetails || current.canViewDetails,
            senderName: view.senderName ?? current.senderName,
            senderUsername: view.senderUsername ?? current.senderUsername,
            wishing: view.wishing ?? current.wishing,
          },
          viewingDetail: Boolean(view.detail ?? current.detail),
          loadingDetail: false,
          actionError: undefined,
        });
      })
      .catch((error: unknown) => {
        if (this.closed || gen !== this.generation || controller.signal.aborted || this.state.status !== "ready") return;
        this.emit({
          ...this.state,
          loadingDetail: false,
          actionError: classifyRedPacketError(error),
        });
      });
  }

  /** Load the next page of claim records when pagination fields are present. */
  loadMore(): void {
    if (this.state.status !== "ready" || this.state.opening || this.state.loadingDetail || this.state.loadingMore) return;
    const currentDetail = this.state.view.detail;
    if (currentDetail?.nextOffset == null || !currentDetail.beforeTimestamp) return;
    this.controller?.abort();
    const controller = new AbortController();
    this.controller = controller;
    const gen = ++this.generation;
    this.emit({ ...this.state, loadingMore: true, actionError: undefined });
    void this.client
      .redPacket(
        this.target.accountId,
        this.target.messageId,
        { detail: true, offset: currentDetail.nextOffset, beforeTimestamp: currentDetail.beforeTimestamp },
        controller.signal,
      )
      .then((nextView) => {
        if (this.closed || gen !== this.generation || this.state.status !== "ready") return;
        const current = this.state.view;
        const merged = nextView.detail ? mergeDetailPage(current.detail, nextView.detail) : current.detail;
        this.emit({
          ...this.state,
          view: {
            ...current,
            senderName: current.senderName ?? nextView.senderName,
            senderUsername: current.senderUsername ?? nextView.senderUsername,
            wishing: current.wishing ?? nextView.wishing,
            detail: merged,
          },
          loadingMore: false,
          actionError: undefined,
        });
      })
      .catch((error: unknown) => {
        if (this.closed || gen !== this.generation || controller.signal.aborted || this.state.status !== "ready") return;
        this.emit({
          ...this.state,
          loadingMore: false,
          actionError: classifyRedPacketError(error),
        });
      });
  }

  close(): void {
    this.closed = true;
    this.generation += 1;
    this.controller?.abort();
    this.controller = null;
  }
}
