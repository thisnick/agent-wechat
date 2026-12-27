import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { GroupPin, NativeGroup, NativeMessage } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { useConversationNavigation } from "./conversation-navigation.tsx";
import { canManageGroupPins, describeGroupPinError, isOrdinaryGroupId } from "./group-admin-helpers.ts";
import { GroupPinDialog, type GroupPinDialogState } from "./group-pin-dialogs.tsx";
import { findPinnedMessage, mergePinnedMessage, pinBannerSignature, removePinnedMessage, sortGroupPins } from "./group-pins-state.ts";
import { useRemoteGroupPinRefresh } from "./group-pins-sync.ts";
import { isUnsupportedHubRoute } from "./readable-error.ts";
import "./group-pins.css";

export type GroupPinJumpOutcome = "revealed" | "unavailable" | "cancelled";

export type GroupPinsContextValue = {
  accountId: string | null;
  groupId: string | null;
  isOrdinaryJoinedGroup: boolean;
  supported: boolean;
  canManage: boolean;
  connected: boolean;
  pins: GroupPin[];
  loading: boolean;
  loaded: boolean;
  busy: boolean;
  error: { message: string; uncertain: boolean } | null;
  bannerDismissed: boolean;
  dismissBanner: () => void;
  refresh: () => Promise<void>;
  findPin: (message: Pick<NativeMessage, "id" | "serverId">) => GroupPin | undefined;
  requestPin: (message: NativeMessage) => void;
  requestUnpin: (pin: GroupPin) => void;
  jumpToPin: (pin: GroupPin) => Promise<GroupPinJumpOutcome>;
  openDetailsToPins: () => void;
  registerPinsSection: (element: HTMLElement | null) => void;
};

const GroupPinsContext = createContext<GroupPinsContextValue | null>(null);

export const useGroupPins = (): GroupPinsContextValue | null => useContext(GroupPinsContext);

const NARROW_OVERLAY_MAX_WIDTH = 980;

/**
 * Coordinates the open group's live pinned-message list, top dismissible strip, message-menu
 * Pin/Unpin entry points, side-panel list, and confirmation dialogs under one request fence.
 */
export function GroupPinsProvider({
  connection,
  accountId,
  group,
  connected,
  ownUsername,
  detailsOpen,
  resolveName,
  onOpenDetails,
  onCloseDetails,
  remoteRefreshDebounceMs,
  children,
}: {
  connection: Connection;
  accountId: string | null;
  group: NativeGroup | null;
  connected: boolean;
  ownUsername?: string | null;
  detailsOpen: boolean;
  resolveName: (id: string) => string;
  onOpenDetails: () => void;
  onCloseDetails: () => void;
  remoteRefreshDebounceMs?: number;
  children: ReactNode;
}) {
  const navigation = useConversationNavigation();
  const groupId = group && isOrdinaryGroupId(group.id) ? group.id : null;
  const isOrdinaryJoinedGroup = Boolean(accountId && groupId && group?.isInGroup === true);

  const [routeUnsupported, setRouteUnsupported] = useState(false);
  const [pins, setPins] = useState<GroupPin[]>([]);
  const [loading, setLoading] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ message: string; uncertain: boolean } | null>(null);
  const [dialog, setDialog] = useState<GroupPinDialogState | null>(null);
  const [dismissedSignature, setDismissedSignature] = useState("");

  const supported = !routeUnsupported;
  const canManage = Boolean(connected && isOrdinaryJoinedGroup && supported && canManageGroupPins(group, ownUsername, connection.auth));

  const mountedRef = useRef(true);
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const detailsOpenRef = useRef(detailsOpen);
  detailsOpenRef.current = detailsOpen;
  const onCloseDetailsRef = useRef(onCloseDetails);
  onCloseDetailsRef.current = onCloseDetails;
  const connectionRef = useRef(connection);
  const wasConnectedRef = useRef(connected);
  const generationRef = useRef(0);
  const pinsVersionRef = useRef(0);
  const jumpSeqRef = useRef(0);
  const targetRef = useRef(`${accountId ?? ""}:${groupId ?? ""}`);
  const loadAbortRef = useRef<AbortController | null>(null);
  const mutationAbortRef = useRef<AbortController | null>(null);
  const pinsSectionRef = useRef<HTMLElement | null>(null);
  const pendingScrollToPinsRef = useRef(false);

  const client = connection.session.client;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      jumpSeqRef.current += 1;
    };
  }, []);

  useEffect(() => {
    const connectionChanged = connectionRef.current !== connection;
    const reconnected = !wasConnectedRef.current && connected;
    connectionRef.current = connection;
    wasConnectedRef.current = connected;
    if (connectionChanged || reconnected) {
      setRouteUnsupported(false);
    }
  }, [connected, connection]);

  const startBackgroundResync = useCallback(
    (targetAccountId: string, targetGroupId: string, generation: number) => {
      loadAbortRef.current?.abort();
      setLoading(false);
      const controller = new AbortController();
      loadAbortRef.current = controller;
      const version = ++pinsVersionRef.current;
      void client
        .groupPins(targetAccountId, targetGroupId, controller.signal)
        .then((response) => {
          if (!controller.signal.aborted && generation === generationRef.current && version === pinsVersionRef.current) {
            setPins(sortGroupPins(response.items));
            setLoaded(true);
          }
        })
        .catch(() => {})
        .finally(() => {
          if (loadAbortRef.current === controller) loadAbortRef.current = null;
        });
    },
    [client],
  );

  const refresh = useCallback(async () => {
    if (!accountId || !groupId || !isOrdinaryJoinedGroup || !connected || routeUnsupported) return;
    loadAbortRef.current?.abort();
    const controller = new AbortController();
    loadAbortRef.current = controller;
    const generation = generationRef.current;
    const version = ++pinsVersionRef.current;
    setLoading(true);
    setError(null);
    try {
      const response = await client.groupPins(accountId, groupId, controller.signal);
      if (controller.signal.aborted || generation !== generationRef.current || version !== pinsVersionRef.current) return;
      setPins(sortGroupPins(response.items));
      setLoaded(true);
    } catch (cause) {
      if (controller.signal.aborted || generation !== generationRef.current || version !== pinsVersionRef.current) return;
      if (isUnsupportedHubRoute(cause)) {
        setRouteUnsupported(true);
        setPins([]);
        setLoaded(false);
        setError(null);
        return;
      }
      const info = describeGroupPinError(cause);
      setError({ message: info.message, uncertain: info.uncertain });
    } finally {
      if (loadAbortRef.current === controller) loadAbortRef.current = null;
      if (!controller.signal.aborted && generation === generationRef.current && version === pinsVersionRef.current) {
        setLoading(false);
      }
    }
  }, [accountId, client, connected, groupId, isOrdinaryJoinedGroup, routeUnsupported]);

  useEffect(() => {
    const nextTarget = `${accountId ?? ""}:${groupId ?? ""}`;
    if (targetRef.current !== nextTarget) {
      targetRef.current = nextTarget;
      generationRef.current += 1;
      pinsVersionRef.current += 1;
      jumpSeqRef.current += 1;
      loadAbortRef.current?.abort();
      mutationAbortRef.current?.abort();
      setPins([]);
      setLoading(false);
      setLoaded(false);
      setBusy(false);
      setError(null);
      setDialog(null);
      setDismissedSignature("");
      pendingScrollToPinsRef.current = false;
    }
    return () => {
      loadAbortRef.current?.abort();
      mutationAbortRef.current?.abort();
    };
  }, [accountId, groupId]);

  useEffect(() => {
    if (isOrdinaryJoinedGroup) return;
    loadAbortRef.current?.abort();
    pinsVersionRef.current += 1;
    setPins([]);
    setLoading(false);
    setLoaded(false);
    setError(null);
    if (!busy) setDialog(null);
  }, [busy, isOrdinaryJoinedGroup]);

  useEffect(() => {
    if (!isOrdinaryJoinedGroup || !connected || routeUnsupported) return;
    void refresh();
  }, [isOrdinaryJoinedGroup, connected, routeUnsupported, refresh]);

  useRemoteGroupPinRefresh({
    session: connection.session,
    accountId,
    groupId,
    enabled: isOrdinaryJoinedGroup && connected && supported,
    busyRef,
    onRefresh: () => {
      void refresh();
    },
    debounceMs: remoteRefreshDebounceMs,
  });

  const scrollPinsSectionIntoView = useCallback(() => {
    const section = pinsSectionRef.current;
    if (!section) return false;
    section.scrollIntoView({ behavior: "smooth", block: "start" });
    return true;
  }, []);

  const registerPinsSection = useCallback((element: HTMLElement | null) => {
    pinsSectionRef.current = element;
    if (element && pendingScrollToPinsRef.current) {
      pendingScrollToPinsRef.current = false;
      requestAnimationFrame(() => {
        element.scrollIntoView({ behavior: "smooth", block: "start" });
      });
    }
  }, []);

  const openDetailsToPins = useCallback(() => {
    if (detailsOpen && scrollPinsSectionIntoView()) return;
    pendingScrollToPinsRef.current = true;
    if (!detailsOpen) onOpenDetails();
  }, [detailsOpen, onOpenDetails, scrollPinsSectionIntoView]);

  const jumpToPin = useCallback(
    async (pin: GroupPin): Promise<GroupPinJumpOutcome> => {
      if (!pin.messageId || !navigation) return "unavailable";
      const seq = ++jumpSeqRef.current;
      const generation = generationRef.current;
      const outcome = await navigation.reveal(pin.messageId);
      if (!mountedRef.current || seq !== jumpSeqRef.current || generation !== generationRef.current || outcome.status === "cancelled") {
        return "cancelled";
      }
      if (outcome.status === "found") {
        if (detailsOpenRef.current && typeof window !== "undefined" && window.innerWidth <= NARROW_OVERLAY_MAX_WIDTH) {
          onCloseDetailsRef.current();
        }
        return "revealed";
      }
      return "unavailable";
    },
    [navigation],
  );

  const hasActiveLoad = useCallback(() => Boolean(loadAbortRef.current && !loadAbortRef.current.signal.aborted), []);

  const cancelActiveLoad = useCallback(() => {
    const active = Boolean(loadAbortRef.current && !loadAbortRef.current.signal.aborted);
    loadAbortRef.current?.abort();
    loadAbortRef.current = null;
    setLoading(false);
    return active;
  }, []);

  const runPin = useCallback(
    async (message: NativeMessage, replaceEarliest: boolean, replacedPinId?: number) => {
      if (!accountId || !groupId || !canManage || busy) return;
      const cancelledLoad = cancelActiveLoad();
      mutationAbortRef.current?.abort();
      const controller = new AbortController();
      mutationAbortRef.current = controller;
      const generation = generationRef.current;
      setBusy(true);
      setDialog((current) => (current ? { ...current, error: null } : null));
      try {
        const added = await client.pinGroupMessage(accountId, groupId, message.id, {
          ...(replaceEarliest ? { replaceEarliest: true } : {}),
          signal: controller.signal,
        });
        if (controller.signal.aborted || generation !== generationRef.current) return;
        cancelActiveLoad();
        pinsVersionRef.current += 1;
        setPins((current) => mergePinnedMessage(current, added, replacedPinId));
        setLoaded(true);
        setError(null);
        setDialog(null);
        // Sync authoritative list under shared loadAbortRef + pinsVersionRef; preserve local merge if refresh fails.
        startBackgroundResync(accountId, groupId, generation);
      } catch (cause) {
        if (controller.signal.aborted || generation !== generationRef.current) return;
        const info = describeGroupPinError(cause);
        if (!replaceEarliest && info.limitReached) {
          setDialog({ kind: "confirm-replace", message, earliestPin: info.earliestPin, error: null });
          if (cancelledLoad && !hasActiveLoad()) {
            startBackgroundResync(accountId, groupId, generation);
          }
          return;
        }
        setDialog((current) => (current ? { ...current, error: { message: info.message, uncertain: info.uncertain } } : null));
        if (info.uncertain) {
          setError({ message: info.message, uncertain: true });
        }
        if (cancelledLoad && !hasActiveLoad()) {
          startBackgroundResync(accountId, groupId, generation);
        }
      } finally {
        if (!controller.signal.aborted && generation === generationRef.current) {
          setBusy(false);
        }
      }
    },
    [accountId, busy, canManage, cancelActiveLoad, client, groupId, hasActiveLoad, startBackgroundResync],
  );

  const runUnpin = useCallback(
    async (pin: GroupPin) => {
      if (!accountId || !groupId || !canManage || busy) return;
      const cancelledLoad = cancelActiveLoad();
      mutationAbortRef.current?.abort();
      const controller = new AbortController();
      mutationAbortRef.current = controller;
      const generation = generationRef.current;
      setBusy(true);
      setDialog((current) => (current ? { ...current, error: null } : null));
      try {
        await client.unpinGroupMessage(accountId, groupId, pin.id, controller.signal);
        if (controller.signal.aborted || generation !== generationRef.current) return;
        cancelActiveLoad();
        pinsVersionRef.current += 1;
        setPins((current) => removePinnedMessage(current, pin.id));
        setError(null);
        setDialog(null);
        startBackgroundResync(accountId, groupId, generation);
      } catch (cause) {
        if (controller.signal.aborted || generation !== generationRef.current) return;
        const info = describeGroupPinError(cause);
        if (info.notFound) {
          cancelActiveLoad();
          pinsVersionRef.current += 1;
          setPins((current) => removePinnedMessage(current, pin.id));
          setDialog(null);
          void refresh();
          return;
        }
        setDialog((current) => (current ? { ...current, error: { message: info.message, uncertain: info.uncertain } } : null));
        if (info.uncertain) {
          setError({ message: info.message, uncertain: true });
        }
        if (cancelledLoad && !hasActiveLoad()) {
          startBackgroundResync(accountId, groupId, generation);
        }
      } finally {
        if (!controller.signal.aborted && generation === generationRef.current) {
          setBusy(false);
        }
      }
    },
    [accountId, busy, canManage, cancelActiveLoad, client, groupId, hasActiveLoad, refresh, startBackgroundResync],
  );

  const bannerSig = pinBannerSignature(accountId, groupId, pins);
  const bannerDismissed = Boolean(bannerSig && dismissedSignature === bannerSig);

  const value = useMemo<GroupPinsContextValue>(
    () => ({
      accountId,
      groupId,
      isOrdinaryJoinedGroup,
      supported,
      canManage,
      connected,
      pins,
      loading,
      loaded,
      busy,
      error,
      bannerDismissed,
      dismissBanner: () => {
        if (bannerSig) setDismissedSignature(bannerSig);
      },
      refresh,
      findPin: (message) => findPinnedMessage(pins, message),
      requestPin: (message) => {
        if (!canManage || busy) return;
        setDialog({ kind: "confirm-pin", message, error: null });
      },
      requestUnpin: (pin) => {
        if (!canManage || busy) return;
        setDialog({ kind: "confirm-unpin", pin, error: null });
      },
      jumpToPin,
      openDetailsToPins,
      registerPinsSection,
    }),
    [
      accountId,
      bannerDismissed,
      bannerSig,
      busy,
      canManage,
      connected,
      error,
      groupId,
      isOrdinaryJoinedGroup,
      jumpToPin,
      loaded,
      loading,
      openDetailsToPins,
      pins,
      refresh,
      registerPinsSection,
      supported,
    ],
  );

  return (
    <GroupPinsContext.Provider value={value}>
      {children}
      {dialog && (
        <GroupPinDialog
          dialog={dialog}
          busy={busy}
          canConfirm={canManage}
          connected={connected}
          resolveName={resolveName}
          onConfirmPin={(message) => void runPin(message, false)}
          onConfirmReplace={(message, earliestPin) => void runPin(message, true, earliestPin?.id)}
          onConfirmUnpin={(pin) => void runUnpin(pin)}
          onRefreshPins={() => void refresh()}
          onClose={() => {
            if (!busy) setDialog(null);
          }}
        />
      )}
    </GroupPinsContext.Provider>
  );
}
