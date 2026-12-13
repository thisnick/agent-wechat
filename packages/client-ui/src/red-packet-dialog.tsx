import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { Gift } from "lucide-react";
import type { RedPacketDetail, RedPacketOpenResult, RedPacketView } from "@agent-wechat/shared";
import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { canRetryRedPacket, formatClaimTime, formatFen, type RedPacketProblem, RedPacketViewer } from "./red-packet.ts";
import { Avatar, Icon } from "./ui.tsx";
import "./red-packet-dialog.css";

function problemText(problem: RedPacketProblem): string {
  switch (problem) {
    case "not_eligible":
      return t("redPacket.notEligible");
    case "unavailable":
      return t("redPacket.unavailable");
    case "signed_out":
      return t("redPacket.signedOut");
    case "offline":
      return t("redPacket.offline");
    case "failed":
      return t("redPacket.failed");
  }
}

function refusalNotice(result: RedPacketOpenResult): string {
  if (result.errorMessage?.trim()) return result.errorMessage.trim();
  switch (result.refusal) {
    case "real_name_required":
      return t("redPacket.realNameRequired");
    case "intercepted":
      return t("redPacket.intercepted");
    case "phone_required":
      return t("redPacket.phoneRequired");
    default:
      return t("redPacket.refused");
  }
}

function SenderHeader({
  connection,
  account,
  senderName,
  senderUsername,
}: {
  connection: Connection;
  account: string;
  senderName?: string;
  senderUsername?: string;
}) {
  const displayName = senderName?.trim();
  const avatarName = displayName || t("messageSummary.redPacket");
  const heading = displayName ? t("redPacket.senderPacket", { name: displayName }) : t("messageSummary.redPacket");
  return (
    <div className="red-packet-sender">
      <span className="red-packet-avatar" aria-hidden="true">
        {senderUsername ? <HubAvatar connection={connection} account={account} username={senderUsername} name={avatarName} /> : <Avatar name={avatarName} />}
      </span>
      <span className="red-packet-sender-name">{emojiText(heading)}</span>
    </div>
  );
}

function RedPacketCover({
  connection,
  account,
  view,
  fallbackGreeting,
  opening,
  loadingDetail,
  openResult,
  actionError,
  onOpen,
  onViewDetails,
  onRefresh,
  close,
}: {
  connection: Connection;
  account: string;
  view: RedPacketView;
  fallbackGreeting: string;
  opening: boolean;
  loadingDetail: boolean;
  openResult?: RedPacketOpenResult;
  actionError?: RedPacketProblem;
  onOpen: () => void;
  onViewDetails: () => void;
  onRefresh: () => void;
  close: () => void;
}) {
  const senderName = view.senderName?.trim();
  const greeting = view.wishing?.trim() || fallbackGreeting;
  return (
    <div className="red-packet-cover">
      <button type="button" className="red-packet-close" aria-label={t("contactsUi.close")} onClick={close}>
        <Icon name="close" />
      </button>
      <div className="red-packet-cover-top">
        <SenderHeader connection={connection} account={account} senderName={senderName} senderUsername={view.senderUsername} />
        <p className="red-packet-wishing">{emojiText(greeting)}</p>
        {view.statusMessage?.trim() && <p className="red-packet-status-line">{emojiText(view.statusMessage.trim())}</p>}
        {view.extraMessage?.trim() && <p className="red-packet-extra-line">{emojiText(view.extraMessage.trim())}</p>}
      </div>
      <div className="red-packet-cover-body">
        {view.canOpen && (
          <button
            type="button"
            className={`red-packet-open-btn${opening ? " is-opening" : ""}`}
            disabled={opening || loadingDetail}
            aria-label={t("redPacket.openButton")}
            onClick={onOpen}
          >
            {opening ? <Spinner size="md" /> : <span>{t("redPacket.openSeal")}</span>}
          </button>
        )}
        {openResult?.outcome === "refused" && (
          <div className="red-packet-callout" role="alert">
            <p>{emojiText(refusalNotice(openResult))}</p>
            {openResult.refusal === "real_name_required" && openResult.errorMessage?.trim() && (
              <p className="red-packet-callout-hint">{t("redPacket.realNameHint")}</p>
            )}
          </div>
        )}
        {openResult?.outcome === "unknown" && (
          <div className="red-packet-callout" role="alert">
            <p>{t("redPacket.unknownOutcome")}</p>
            <button type="button" className="red-packet-link-btn" onClick={onRefresh}>
              {t("redPacket.refreshStatus")}
            </button>
          </div>
        )}
        {actionError && (
          <div className="red-packet-callout" role="alert">
            <p>{problemText(actionError)}</p>
          </div>
        )}
        {view.canViewDetails && (
          <button type="button" className="red-packet-link-btn" disabled={opening || loadingDetail} onClick={onViewDetails}>
            {loadingDetail ? t("redPacket.loadingDetails") : t("redPacket.viewDetails")}
          </button>
        )}
      </div>
    </div>
  );
}

function RedPacketDetailView({
  connection,
  account,
  view,
  detail,
  fallbackGreeting,
  systemMessage,
  opening,
  loadingMore,
  actionError,
  onOpen,
  onBack,
  onLoadMore,
  close,
}: {
  connection: Connection;
  account: string;
  view: RedPacketView;
  detail: RedPacketDetail;
  fallbackGreeting: string;
  systemMessage?: string;
  opening: boolean;
  loadingMore: boolean;
  actionError?: RedPacketProblem;
  onOpen: () => void;
  onBack: () => void;
  onLoadMore: () => void;
  close: () => void;
}) {
  const senderName = view.senderName?.trim();
  const greeting = view.wishing?.trim() || fallbackGreeting;
  const depositNote = detail.changeWording?.trim() || systemMessage?.trim() || "";
  const summaryLine =
    detail.headTitle?.trim() || (detail.totalCount > 0 ? t("redPacket.openedProgress", { received: detail.receivedCount, total: detail.totalCount }) : "");
  const hasMore = detail.nextOffset != null && Boolean(detail.beforeTimestamp);
  const seenKeys = new Map<string, number>();
  const keyedRecords = detail.records.map((record) => {
    const base = `${record.recipientUsername || record.recipientName}|${record.receivedAtText || ""}|${record.amountCents}`;
    const count = (seenKeys.get(base) ?? 0) + 1;
    seenKeys.set(base, count);
    return { key: `${base}#${count}`, record };
  });
  return (
    <div className="red-packet-detail">
      <div className="red-packet-detail-hero">
        <button type="button" className="red-packet-close" aria-label={t("contactsUi.close")} onClick={close}>
          <Icon name="close" />
        </button>
        <SenderHeader connection={connection} account={account} senderName={senderName} senderUsername={view.senderUsername} />
        <p className="red-packet-detail-wishing">{emojiText(greeting)}</p>
        {view.canOpen && (
          <div className="red-packet-detail-actions">
            <button
              type="button"
              className="red-packet-detail-open-btn"
              disabled={opening || loadingMore}
              aria-label={t("redPacket.openButton")}
              onClick={onOpen}
            >
              {opening ? <Spinner size="xs" /> : <span>{t("redPacket.openButton")}</span>}
            </button>
            <button type="button" className="red-packet-link-btn" disabled={opening} onClick={onBack}>
              {t("redPacket.backToCover")}
            </button>
          </div>
        )}
      </div>
      <div className="red-packet-detail-scroll">
        {detail.amountCents > 0 ? (
          <div className="red-packet-claimed">
            <div className="red-packet-amount">{formatFen(detail.amountCents)}</div>
            {depositNote && <p className="red-packet-deposit-note">{emojiText(depositNote)}</p>}
          </div>
        ) : view.statusMessage?.trim() ? (
          <div className="red-packet-claimed">
            <p className="red-packet-deposit-note">{emojiText(view.statusMessage.trim())}</p>
          </div>
        ) : null}
        {summaryLine && <div className="red-packet-summary-bar">{emojiText(summaryLine)}</div>}
        {keyedRecords.length > 0 ? (
          <ul className="red-packet-records">
            {keyedRecords.map(({ key, record }) => (
              <li key={key} className="red-packet-record">
                <div className="red-packet-record-main">
                  <span className="red-packet-record-name">{emojiText(record.recipientName || t("redPacket.recipientFallback"))}</span>
                  {record.receivedAtText && <span className="red-packet-record-time">{formatClaimTime(record.receivedAtText)}</span>}
                </div>
                <div className="red-packet-record-right">
                  <span className="red-packet-record-amount">{formatFen(record.amountCents)}</span>
                  {record.gameTips && <span className="red-packet-luck-badge">{emojiText(record.gameTips)}</span>}
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p className="red-packet-empty">{t("redPacket.noClaimsYet")}</p>
        )}
        {actionError && (
          <p className="red-packet-detail-error" role="alert">
            {problemText(actionError)}
          </p>
        )}
        {hasMore && (
          <button type="button" className="red-packet-more-btn" disabled={loadingMore} onClick={onLoadMore}>
            {loadingMore ? t("redPacket.loadingMore") : t("redPacket.loadMore")}
          </button>
        )}
      </div>
    </div>
  );
}

/** Modal dialog for inspecting and opening an ordinary WeChat Red Packet. */
export function RedPacketDialog({
  connection,
  account,
  messageId,
  fallbackGreeting,
  close,
}: {
  connection: Connection;
  account: string;
  messageId: string;
  fallbackGreeting?: string | null;
  close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const backdropDown = useRef(false);
  const [viewer] = useState(() => new RedPacketViewer(connection.session.client, { accountId: account, messageId }));
  const state = useSyncExternalStore(viewer.subscribe, viewer.snapshot);
  const greeting = fallbackGreeting?.trim() || t("messageSummary.redPacket");

  useEffect(() => {
    viewer.load();
    return () => viewer.close();
  }, [viewer]);

  useEffect(() => {
    const target = dialog.current;
    const focused = document.activeElement;
    if (target && !target.open) target.showModal();
    return () => {
      if (target?.open) target.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);

  const title = state.status === "ready" ? state.view.wishing?.trim() || greeting : greeting;

  return createPortal(
    <dialog
      ref={dialog}
      className="red-packet-dialog"
      aria-label={t("redPacket.dialogLabel", { title })}
      aria-busy={state.status === "loading" || (state.status === "ready" && (state.opening || state.loadingDetail || state.loadingMore))}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      onClose={close}
      onWheel={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
      onPointerDown={(event) => {
        event.stopPropagation();
        backdropDown.current = event.target === event.currentTarget;
      }}
      onClick={(event) => {
        if (backdropDown.current && event.target === event.currentTarget) close();
        backdropDown.current = false;
      }}
      onTouchStart={(event) => event.stopPropagation()}
      onTouchMove={(event) => event.stopPropagation()}
      onTouchEnd={(event) => event.stopPropagation()}
    >
      {state.status === "ready" && state.viewingDetail && state.view.detail ? (
        <RedPacketDetailView
          connection={connection}
          account={account}
          view={state.view}
          detail={state.view.detail}
          fallbackGreeting={greeting}
          systemMessage={state.openResult?.systemMessage}
          opening={state.opening}
          loadingMore={state.loadingMore}
          actionError={state.actionError}
          onOpen={() => viewer.open()}
          onBack={() => viewer.showCover()}
          onLoadMore={() => viewer.loadMore()}
          close={close}
        />
      ) : state.status === "ready" ? (
        <RedPacketCover
          connection={connection}
          account={account}
          view={state.view}
          fallbackGreeting={greeting}
          opening={state.opening}
          loadingDetail={state.loadingDetail}
          openResult={state.openResult}
          actionError={state.actionError}
          onOpen={() => viewer.open()}
          onViewDetails={() => viewer.loadDetail()}
          onRefresh={() => viewer.load()}
          close={close}
        />
      ) : state.status === "failed" ? (
        <div className="red-packet-status" role="alert">
          <button type="button" className="red-packet-close is-dark" aria-label={t("contactsUi.close")} onClick={close}>
            <Icon name="close" />
          </button>
          <span className="red-packet-status-icon" aria-hidden="true">
            <Gift size={24} />
          </span>
          <strong>{emojiText(greeting)}</strong>
          <p>{problemText(state.problem)}</p>
          {canRetryRedPacket(state.problem) && (
            <button type="button" className="secondary" onClick={() => viewer.load()}>
              {t("redPacket.tryAgain")}
            </button>
          )}
        </div>
      ) : (
        <div className="red-packet-status" role="status">
          <button type="button" className="red-packet-close is-dark" aria-label={t("contactsUi.close")} onClick={close}>
            <Icon name="close" />
          </button>
          <Spinner size="md" />
          <strong>{emojiText(greeting)}</strong>
          <p>{t("redPacket.loading")}</p>
        </div>
      )}
    </dialog>,
    document.body,
  );
}
