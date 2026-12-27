import { type KeyboardEvent, type PointerEvent, useCallback, useEffect, useRef, useState } from "react";
import type { WechatLookupEntryState, WechatLookupTarget } from "./omni-search-types.ts";

/**
 * Controls `cmdk`'s selected item value so:
 * 1. Stale local results (and premature `On WeChat` auto-selection) can never be
 *    highlighted or activated by `Enter` while a new query is debouncing or loading.
 * 2. Activating an `On WeChat` lookup keeps selection off unrelated rows while
 *    the request is in flight (so a second `Enter` never opens a local hit or
 *    starts the sibling WeChat lookup), then moves selection onto the found row
 *    (or back to the find row if cancelled).
 *
 * Explicit keyboard navigation (`ArrowDown`/`ArrowUp`/`Home`/`End`) or pointer
 * hover over an enabled item still works immediately.
 */
function isHoldingWechatStatus(status: WechatLookupEntryState["status"]): boolean {
  return status === "loading" || status === "not_found" || status === "error" || status === "unsupported";
}

export function useOmniCommandSelection({
  queryKey,
  pending,
  selectableValues,
  wechatEntries,
}: {
  queryKey: string;
  pending: boolean;
  selectableValues: readonly string[];
  wechatEntries?: Record<WechatLookupTarget, WechatLookupEntryState>;
}) {
  const [selectedValue, setSelectedValue] = useState("");
  const [userSelectedKey, setUserSelectedKey] = useState<string | null>(null);
  const [pendingBlock, setPendingBlock] = useState(0);
  const [trackedWechat, setTrackedWechat] = useState<{ key: string; target: WechatLookupTarget } | null>(null);
  const userInteractingRef = useRef(false);

  // Drop prior per-query selection/hold state on query or scope changes so
  // returning to an earlier queryKey never resurrects a stale hold or bypasses pending.
  useEffect(() => {
    setTrackedWechat((current) => (current && current.key !== queryKey ? null : current));
    setUserSelectedKey((current) => (current && current !== queryKey ? null : current));
  }, [queryKey]);

  const activeTrackedTarget = trackedWechat?.key === queryKey ? trackedWechat.target : null;
  const trackedEntry = activeTrackedTarget && wechatEntries ? wechatEntries[activeTrackedTarget] : null;
  const holdingWechatLookup = Boolean(activeTrackedTarget && trackedEntry && isHoldingWechatStatus(trackedEntry.status));

  useEffect(() => {
    if (pending) return;
    if (activeTrackedTarget && trackedEntry) {
      if (isHoldingWechatStatus(trackedEntry.status)) {
        return;
      }
      const targetValue = trackedEntry.status === "found" ? `wechat:${activeTrackedTarget}:found` : `wechat:${activeTrackedTarget}:find`;
      if (selectableValues.includes(targetValue)) {
        if (selectedValue !== targetValue) setSelectedValue(targetValue);
        setUserSelectedKey(queryKey);
        setTrackedWechat(null);
        return;
      }
      setTrackedWechat(null);
    }
    const first = selectableValues[0] ?? "";
    if (userSelectedKey === queryKey && selectedValue && selectableValues.includes(selectedValue)) return;
    if (selectedValue !== first) setSelectedValue(first);
  }, [pending, activeTrackedTarget, trackedEntry, selectableValues, userSelectedKey, queryKey, selectedValue]);

  const markKeyboardInteracting = () => {
    userInteractingRef.current = true;
    queueMicrotask(() => {
      userInteractingRef.current = false;
    });
  };

  const trackWechatLookup = useCallback(
    (target: WechatLookupTarget) => {
      userInteractingRef.current = false;
      setTrackedWechat({ key: queryKey, target });
    },
    [queryKey],
  );

  const onValueChange = (nextValue: string) => {
    const userInitiated = userInteractingRef.current;
    if ((pending || holdingWechatLookup) && !userInitiated) {
      setPendingBlock((count) => count + 1);
      return;
    }
    userInteractingRef.current = false;
    if (!userInitiated) {
      // Automatic `cmdk` fallback (e.g. an item mounting before `useEffect` sets
      // the default, or a selected item unmounting): never lock `userSelectedKey`,
      // so higher-ranked results arriving from parallel sources still become row 1.
      setSelectedValue(nextValue);
      setUserSelectedKey((current) => (current === queryKey ? null : current));
      return;
    }
    setTrackedWechat(null);
    setSelectedValue(nextValue);
    setUserSelectedKey(queryKey);
  };

  const isUserSelectedForQuery = userSelectedKey === queryKey && Boolean(selectedValue);

  const onDialogKeyDown = (event: KeyboardEvent) => {
    if (
      event.key === "ArrowDown" ||
      event.key === "ArrowUp" ||
      event.key === "Home" ||
      event.key === "End" ||
      (event.ctrlKey && (event.key === "n" || event.key === "j" || event.key === "p" || event.key === "k"))
    ) {
      markKeyboardInteracting();
      if (event.key === "ArrowUp" && (holdingWechatLookup || (pending && !isUserSelectedForQuery)) && selectableValues.length > 0) {
        event.preventDefault();
        setTrackedWechat(null);
        setSelectedValue(selectableValues[selectableValues.length - 1]);
        setUserSelectedKey(queryKey);
      }
    }
  };

  // Pointer/click events dispatch React's capture and bubble listeners as separate
  // native listeners with a browser microtask checkpoint in between, so arm the
  // flag in capture without a microtask and clear it in the list's bubble handlers.
  const onListPointerMove = (event: Pick<PointerEvent, "target">) => {
    if (event.target instanceof Element && event.target.closest('[cmdk-item]:not([aria-disabled="true"])')) {
      userInteractingRef.current = true;
    }
  };

  const onListClick = (event: Pick<PointerEvent, "target">) => {
    if (event.target instanceof Element && !event.target.closest("button") && event.target.closest('[cmdk-item]:not([aria-disabled="true"])')) {
      userInteractingRef.current = true;
    }
  };

  const clearListPointerInteraction = () => {
    userInteractingRef.current = false;
  };

  let value: string;
  if (pending && !isUserSelectedForQuery) {
    value = `__pending__:${pendingBlock}`;
  } else if (holdingWechatLookup && activeTrackedTarget) {
    value = `__wechat_hold__:${activeTrackedTarget}:${pendingBlock}`;
  } else if (activeTrackedTarget && trackedEntry?.status === "found" && selectableValues.includes(`wechat:${activeTrackedTarget}:found`)) {
    value = `wechat:${activeTrackedTarget}:found`;
  } else if (activeTrackedTarget && trackedEntry?.status === "idle" && selectableValues.includes(`wechat:${activeTrackedTarget}:find`)) {
    value = `wechat:${activeTrackedTarget}:find`;
  } else {
    value = selectedValue;
  }

  return { value, onValueChange, onDialogKeyDown, onListPointerMove, onListClick, clearListPointerInteraction, trackWechatLookup };
}
