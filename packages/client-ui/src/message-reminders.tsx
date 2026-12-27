import { NativeApiError, type MessageReminder, type NativeMessage } from "@agent-wechat/shared";
import {
  createContext,
  type CSSProperties,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";
import type { Connection } from "./connection.ts";
import type { DesktopReminderJump } from "./desktop-actions.ts";
import { emojiText } from "./emoji-text.ts";
import { forwardMessagePreviewText } from "./forward-helpers.ts";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import {
  activeUpcomingReminders,
  buildReminderPresets,
  EMPTY_REMINDERS_STATE,
  formatDateInputValue,
  formatReminderWhen,
  formatTimeInputValue,
  isOnReminderChatRoute,
  isUncertainReminderError,
  parseLocalDateTime,
  ReminderJumpController,
  toRfc3339Utc,
  validateReminderTime,
  type ReminderJumpRoute,
  type ReminderPresetId,
} from "./message-reminders-helpers.ts";
import { router } from "./router.ts";
import type { HubSession } from "./session.ts";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { isUnsupportedHubRoute, readableError } from "./readable-error.ts";
import { Icon, Notice, NoticeDescription, NoticeTitle } from "./ui.tsx";
import { useDismissableLayer } from "./use-dismissable-layer.ts";

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SNAPSHOT = () => EMPTY_REMINDERS_STATE;

export type ReminderContextValue = {
  openSetReminder: (message: NativeMessage) => void;
  openRemindersList: () => void;
};

const ReminderContext = createContext<ReminderContextValue | null>(null);

export const ReminderProvider = ReminderContext.Provider;

export function useReminderActions(): ReminderContextValue | null {
  return useContext(ReminderContext);
}

/** Manages reminder popover visibility, initial/reconnect loading, target message dialog, and abortable jump-to-message navigation. */
export function useReminderWorkflow({
  connection,
  session,
  accountId,
  selectedThreadId = null,
  connected = true,
  route,
  here,
  select,
  pendingDesktopJump = null,
  onConsumePendingDesktopJump,
  onMessageNotFound,
  onMessageTooFarBack,
}: {
  connection: Connection;
  session: HubSession;
  accountId: string | null;
  selectedThreadId?: string | null;
  connected?: boolean;
  route: ReminderJumpRoute;
  here: { server: string; account: string };
  select: (id: string) => void;
  pendingDesktopJump?: DesktopReminderJump | null;
  onConsumePendingDesktopJump?: (id: number) => void;
  onMessageNotFound?: (threadId: string) => void;
  onMessageTooFarBack?: (threadId: string) => void;
}) {
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [dialogMessage, setDialogMessage] = useState<NativeMessage | null>(null);
  const jumpRef = useRef<ReminderJumpController | null>(null);
  if (!jumpRef.current) jumpRef.current = new ReminderJumpController();
  const consumedDesktopJumpIdRef = useRef<number | null>(null);
  const routeRef = useRef(route);
  routeRef.current = route;
  const scopeRef = useRef({ accountId, connection });

  useEffect(() => {
    if (scopeRef.current.accountId === accountId && scopeRef.current.connection === connection) return;
    scopeRef.current = { accountId, connection };
    setPopoverOpen(false);
    setDialogMessage(null);
    jumpRef.current?.cancel();
  }, [accountId, connection]);

  const routeAccount = "account" in route ? route.account : undefined;
  const routeThread = "thread" in route ? route.thread : undefined;
  useEffect(() => {
    jumpRef.current?.syncContext(accountId, { name: route.name, account: routeAccount, thread: routeThread });
  }, [accountId, route.name, routeAccount, routeThread]);

  // Run a queued desktop reminder-notification jump (when the alert had no local `messageId`)
  // once the target account and chat are active on the chat route.
  useEffect(() => {
    if (!pendingDesktopJump || !accountId || !jumpRef.current) return;
    if (consumedDesktopJumpIdRef.current === pendingDesktopJump.id) return;
    if (accountId !== pendingDesktopJump.accountId || selectedThreadId !== pendingDesktopJump.threadId) return;
    if (!isOnReminderChatRoute({ name: route.name, account: routeAccount, thread: routeThread }, pendingDesktopJump.accountId, pendingDesktopJump.threadId)) {
      return;
    }
    consumedDesktopJumpIdRef.current = pendingDesktopJump.id;
    onConsumePendingDesktopJump?.(pendingDesktopJump.id);
    const server = here.server;
    const account = here.account;
    void jumpRef.current.start({
      accountId,
      reminder: {
        id: `desktop-notification-${pendingDesktopJump.id}`,
        threadId: pendingDesktopJump.threadId,
        threadName: null,
        serverId: pendingDesktopJump.serverId,
        text: "",
        remindAt: "",
        createdAt: null,
      },
      select: () => {},
      reveal: (serverId, signal, maxPages) => session.revealMessageByServerId(serverId, signal, maxPages),
      getRoute: () => routeRef.current,
      onFound: (threadId, messageId) => {
        router.replace({ name: "message", server, account, thread: threadId, message: messageId });
      },
      onNotFound: onMessageNotFound,
      onLimitReached: onMessageTooFarBack,
    });
  }, [
    accountId,
    here.account,
    here.server,
    onConsumePendingDesktopJump,
    onMessageNotFound,
    onMessageTooFarBack,
    pendingDesktopJump,
    route.name,
    routeAccount,
    routeThread,
    selectedThreadId,
    session,
  ]);

  // Load reminders once at app start, account switch, and reconnect (never polling).
  useEffect(() => {
    if (!accountId || !connected || !connection.messageReminders) return;
    void connection.messageReminders.refresh(accountId);
  }, [accountId, connected, connection]);

  useEffect(() => {
    return () => {
      jumpRef.current?.cancel();
    };
  }, []);

  const jumpToReminder = useCallback(
    (reminder: MessageReminder) => {
      if (!accountId || !jumpRef.current) return;
      void jumpRef.current.start({
        accountId,
        reminder,
        select,
        reveal: (serverId, signal, maxPages) => session.revealMessageByServerId(serverId, signal, maxPages),
        getRoute: () => routeRef.current,
        onFound: (threadId, messageId) => {
          router.replace({ name: "message", ...here, thread: threadId, message: messageId });
        },
        onNotFound: onMessageNotFound,
        onLimitReached: onMessageTooFarBack,
      });
    },
    [accountId, here, onMessageNotFound, onMessageTooFarBack, select, session],
  );

  const actions = useMemo<ReminderContextValue>(
    () => ({
      openSetReminder(message: NativeMessage) {
        setPopoverOpen(false);
        setDialogMessage(message);
      },
      openRemindersList() {
        setPopoverOpen(true);
      },
    }),
    [],
  );

  return {
    popoverOpen,
    setPopoverOpen,
    dialogMessage,
    setDialogMessage,
    jumpToReminder,
    actions,
  };
}

const POPOVER_WIDTH = 296;
const POPOVER_GAP = 8;
const VIEWPORT_MARGIN = 12;

function computePopoverStyle(trigger: HTMLElement): CSSProperties | undefined {
  if (typeof trigger.getBoundingClientRect !== "function") return undefined;
  const vw = window.innerWidth || 0;
  const vh = window.innerHeight || 0;
  if (vw <= 0 || vh <= 0) return undefined;
  const rect = trigger.getBoundingClientRect();
  const sidebar = typeof trigger.closest === "function" ? trigger.closest(".sidebar") : null;
  const sidebarRect = sidebar && typeof sidebar.getBoundingClientRect === "function" ? sidebar.getBoundingClientRect() : null;
  const minLeft = sidebarRect && sidebarRect.width > 0 ? Math.max(VIEWPORT_MARGIN, Math.round(sidebarRect.left) + VIEWPORT_MARGIN) : VIEWPORT_MARGIN;
  const width = Math.min(POPOVER_WIDTH, Math.max(220, vw - minLeft - VIEWPORT_MARGIN));
  if (rect.width === 0 && rect.height === 0) {
    const top = Math.min(64, Math.max(VIEWPORT_MARGIN, vh - 220));
    return {
      position: "fixed",
      left: `${minLeft}px`,
      top: `${top}px`,
      width: `${width}px`,
      maxHeight: `${Math.max(180, Math.min(520, vh - top - VIEWPORT_MARGIN))}px`,
    };
  }
  const preferredLeft = rect.right - width;
  const left = Math.max(minLeft, Math.min(preferredLeft, vw - width - VIEWPORT_MARGIN));
  const top = Math.max(VIEWPORT_MARGIN, Math.min(rect.bottom + POPOVER_GAP, vh - 200));
  const maxHeight = Math.max(180, Math.min(520, vh - top - VIEWPORT_MARGIN));
  return {
    position: "fixed",
    left: `${Math.round(left)}px`,
    top: `${Math.round(top)}px`,
    width: `${width}px`,
    maxHeight: `${Math.floor(maxHeight)}px`,
  };
}

/** Clock icon button + count badge in the Messages sidebar header, opening the upcoming reminders popover. */
export function RemindersHeaderButton({
  connection,
  accountId,
  open,
  onOpenChange,
  resolveName,
  onSelectReminder,
}: {
  connection: Connection;
  accountId: string | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  resolveName: (threadId: string) => string;
  onSelectReminder: (reminder: MessageReminder) => void;
}) {
  const store = connection.messageReminders;
  const state = useSyncExternalStore(
    store ? store.subscribe : NOOP_SUBSCRIBE,
    store && accountId ? () => store.state(accountId) : EMPTY_SNAPSHOT,
    EMPTY_SNAPSHOT,
  );
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [panelStyle, setPanelStyle] = useState<CSSProperties | undefined>(undefined);

  // Refresh once when the popover opens so the list reflects reminders created on other devices too.
  useEffect(() => {
    if (!open || !store || !accountId) return;
    void store.refresh(accountId);
  }, [open, store, accountId]);

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    setPanelStyle(computePopoverStyle(trigger));
  }, []);

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
    window.addEventListener("resize", updatePosition);
    return () => window.removeEventListener("resize", updatePosition);
  }, [open, updatePosition]);

  useDismissableLayer(open, {
    isInside: (target) =>
      Boolean(
        triggerRef.current?.contains(target) || panelRef.current?.contains(target) || (target instanceof Element && target.closest(".info-popover-panel")),
      ),
    onDismiss: () => onOpenChange(false),
    onEscapeDismiss: () => {
      onOpenChange(false);
      triggerRef.current?.focus();
    },
  });

  if (!store || !accountId) return null;

  const activeItems = activeUpcomingReminders(state.items);
  const count = activeItems.length;
  const buttonLabel = count > 0 ? t("messageReminders.headerLabelCount", { count }) : t("messageReminders.headerLabel");
  const canPortal = typeof document !== "undefined" && Boolean(document.body) && typeof window !== "undefined" && typeof window.getComputedStyle === "function";

  const popover = open ? (
    <div ref={panelRef} className="reminders-popover" style={panelStyle} role="dialog" aria-label={t("messageReminders.popoverLabel")}>
      <div className="reminders-pop-head">
        <h3>
          <Icon name="clock" />
          <span>{t("messageReminders.title")}</span>
          <InfoPopover label={t("messageReminders.aboutLabel")} placement="bottom" align="start">
            {t("messageReminders.aboutBody")}
          </InfoPopover>
        </h3>
        <div className="reminders-pop-head-actions">
          <button
            type="button"
            className="icon-btn icon-btn-sm"
            aria-label={t("messageReminders.refresh")}
            title={t("messageReminders.refresh")}
            disabled={state.loading}
            onClick={() => void store.refresh(accountId)}
          >
            <Icon name="refresh" />
          </button>
          <button
            type="button"
            className="icon-btn icon-btn-sm"
            aria-label={t("contactsUi.close")}
            title={t("contactsUi.close")}
            onClick={() => onOpenChange(false)}
          >
            <Icon name="close" />
          </button>
        </div>
      </div>

      <div className="reminders-pop-body">
        {state.removeError && (
          <p className="reminders-inline-error" role="alert">
            {state.removeError}
          </p>
        )}
        {state.routeUnsupported && activeItems.length === 0 ? (
          <Notice>
            <NoticeTitle>{t("messageReminders.hubUpdateTitle")}</NoticeTitle>
            <NoticeDescription>{t("messageReminders.hubUpdateDescription")}</NoticeDescription>
          </Notice>
        ) : state.loading && activeItems.length === 0 ? (
          <div className="reminders-status-row" role="status">
            <Spinner size="xs" tone="accent" />
            <span>{t("messageReminders.loading")}</span>
          </div>
        ) : state.error && activeItems.length === 0 ? (
          <div className="reminders-error-box" role="alert">
            <p>{state.error}</p>
            {!state.permissionDenied && (
              <button type="button" className="secondary" onClick={() => void store.refresh(accountId)}>
                {t("messageReminders.retry")}
              </button>
            )}
          </div>
        ) : activeItems.length === 0 ? (
          <p className="reminders-empty">{t("messageReminders.empty")}</p>
        ) : (
          <>
            {state.error && (
              <p className="reminders-inline-error" role="alert">
                {state.error}
              </p>
            )}
            {activeItems.map((item) => {
              const chatLabel = item.threadName?.trim() || resolveName(item.threadId);
              const removing = state.removingIds.includes(item.id);
              return (
                <div key={item.id} className="reminder-card">
                  <button
                    type="button"
                    className="reminder-card-main"
                    onClick={() => {
                      onOpenChange(false);
                      onSelectReminder(item);
                    }}
                  >
                    <span className="reminder-time-pill">
                      <Icon name="clock" />
                      {formatReminderWhen(item.remindAt)}
                    </span>
                    <span className="reminder-snippet">{emojiText(item.text)}</span>
                    <span className="reminder-chat">{chatLabel}</span>
                  </button>
                  <button
                    type="button"
                    className="reminder-remove-btn"
                    aria-label={t("messageReminders.remove")}
                    title={t("messageReminders.remove")}
                    disabled={removing}
                    onClick={() => void store.remove(accountId, item.id)}
                  >
                    {removing ? <Spinner size="xs" /> : <Icon name="trash" />}
                  </button>
                </div>
              );
            })}
          </>
        )}
      </div>
    </div>
  ) : null;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`icon-btn reminders-header-btn${open ? " is-active" : ""}`}
        aria-label={buttonLabel}
        aria-expanded={open}
        aria-haspopup="dialog"
        title={t("messageReminders.title")}
        onClick={() => onOpenChange(!open)}
      >
        <Icon name="clock" />
        {count > 0 && (
          <span className="reminders-header-dot" aria-hidden="true">
            {count > 99 ? "99+" : count}
          </span>
        )}
      </button>
      {popover && (canPortal ? createPortal(popover, document.body) : popover)}
    </>
  );
}

/** Modal dialog for scheduling a WeChat reminder on one chat message. */
export function SetReminderDialog({
  connection,
  accountId,
  message,
  senderName,
  onClose,
  onSaved,
  onOpenReminders,
}: {
  connection: Connection;
  accountId: string;
  message: NativeMessage;
  senderName: string;
  onClose: () => void;
  onSaved: () => void;
  onOpenReminders: () => void;
}) {
  const titleId = useId();
  const presets = useMemo(() => buildReminderPresets(), []);
  const defaultPreset = presets.at(-1) ?? presets[0];
  const [activePreset, setActivePreset] = useState<ReminderPresetId | null>(defaultPreset.id);
  const [dateValue, setDateValue] = useState(() => formatDateInputValue(defaultPreset.date));
  const [timeValue, setTimeValue] = useState(() => formatTimeInputValue(defaultPreset.date));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [uncertain, setUncertain] = useState(false);
  const [routeUnsupported, setRouteUnsupported] = useState(false);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    return () => {
      abortRef.current?.abort();
    };
  }, []);

  const previewText = useMemo(() => forwardMessagePreviewText(message), [message]);

  function selectPreset(id: ReminderPresetId) {
    const fresh = buildReminderPresets().find((p) => p.id === id);
    if (!fresh) return;
    const nextDate = formatDateInputValue(fresh.date);
    const nextTime = formatTimeInputValue(fresh.date);
    setActivePreset(id);
    setDateValue(nextDate);
    setTimeValue(nextTime);
    if (nextDate !== dateValue || nextTime !== timeValue) {
      setError("");
      setUncertain(false);
      setRouteUnsupported(false);
    }
  }

  async function submit() {
    if (busy || !connection.messageReminders) return;
    const chosen = parseLocalDateTime(dateValue, timeValue);
    const validationError = validateReminderTime(chosen);
    if (validationError || !chosen) {
      setError(validationError ?? t("messageReminders.invalidTime"));
      setUncertain(false);
      setRouteUnsupported(false);
      return;
    }
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setBusy(true);
    setError("");
    setUncertain(false);
    setRouteUnsupported(false);
    try {
      await connection.messageReminders.add(accountId, message.id, toRfc3339Utc(chosen), controller.signal);
      if (controller.signal.aborted) return;
      onClose();
      onSaved();
    } catch (err) {
      if (controller.signal.aborted) return;
      if (isUnsupportedHubRoute(err)) {
        setRouteUnsupported(true);
      } else if (isUncertainReminderError(err)) {
        setUncertain(true);
        setError(t("messageReminders.uncertain"));
      } else if (err instanceof NativeApiError && err.status === 403) {
        setError(t("messageReminders.permissionDeniedAdmin"));
      } else {
        setError(readableError(err));
      }
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  return (
    <Dialog className="reminder-dialog" size="sm" labelledBy={titleId} busy={busy} closeDisabled={busy} closeOnBackdrop={false} onClose={onClose}>
      <ModalHeader title={t("messageReminders.dialogTitle")} titleId={titleId} onClose={onClose} closeLabel={t("contactsUi.close")} closeDisabled={busy} />

      <blockquote className="reminder-dialog-quote">
        {senderName && <strong>{senderName}: </strong>}
        <span>{emojiText(previewText)}</span>
      </blockquote>

      <fieldset className="reminder-presets" aria-label={t("messageReminders.presetsLabel")}>
        {presets.map((preset) => (
          <button
            key={preset.id}
            type="button"
            className={`reminder-preset-chip${activePreset === preset.id ? " is-active" : ""}`}
            aria-pressed={activePreset === preset.id}
            disabled={busy}
            onClick={() => selectPreset(preset.id)}
          >
            {preset.label}
          </button>
        ))}
      </fieldset>

      <div className="reminder-custom-row">
        <label className="reminder-field">
          <span>{t("messageReminders.dateLabel")}</span>
          <input
            type="date"
            aria-label={t("messageReminders.dateLabel")}
            value={dateValue}
            disabled={busy}
            onChange={(event) => {
              setActivePreset(null);
              setDateValue(event.target.value);
              setError("");
              setUncertain(false);
              setRouteUnsupported(false);
            }}
          />
        </label>
        <label className="reminder-field">
          <span>{t("messageReminders.timeLabel")}</span>
          <input
            type="time"
            aria-label={t("messageReminders.timeLabel")}
            value={timeValue}
            disabled={busy}
            onChange={(event) => {
              setActivePreset(null);
              setTimeValue(event.target.value);
              setError("");
              setUncertain(false);
              setRouteUnsupported(false);
            }}
          />
        </label>
      </div>

      {routeUnsupported && (
        <Notice>
          <NoticeTitle>{t("messageReminders.hubUpdateTitle")}</NoticeTitle>
          <NoticeDescription>{t("messageReminders.hubUpdateDescription")}</NoticeDescription>
        </Notice>
      )}

      {error && (
        <div className={`reminder-dialog-alert${uncertain ? " is-uncertain" : ""}`} role="alert">
          <span>{error}</span>
          {uncertain && (
            <button
              type="button"
              className="secondary"
              onClick={() => {
                onClose();
                onOpenReminders();
              }}
            >
              {t("messageReminders.checkReminders")}
            </button>
          )}
        </div>
      )}

      <div className="reminder-dialog-foot">
        <button type="button" className="secondary" disabled={busy} onClick={onClose}>
          {t("contactsUi.cancel")}
        </button>
        <button type="button" className="primary" disabled={busy || uncertain} onClick={() => void submit()}>
          {busy ? t("messageReminders.saving") : t("messageReminders.save")}
        </button>
      </div>
    </Dialog>
  );
}
