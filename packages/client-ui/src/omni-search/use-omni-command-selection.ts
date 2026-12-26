import { type KeyboardEvent, type PointerEvent, useEffect, useRef, useState } from "react";

/**
 * Controls `cmdk`'s selected item value so stale local results (and premature
 * `On WeChat` auto-selection) can never be highlighted or activated by `Enter`
 * while a new query is debouncing or loading.
 *
 * Explicit keyboard navigation (`ArrowDown`/`ArrowUp`/`Home`/`End`) or pointer
 * hover over an enabled item still works immediately, and once local results
 * settle the first selectable item is highlighted automatically.
 */
export function useOmniCommandSelection({
  queryKey,
  pending,
  selectableValues,
}: {
  queryKey: string;
  pending: boolean;
  selectableValues: readonly string[];
}) {
  const [selectedValue, setSelectedValue] = useState("");
  const [userSelectedKey, setUserSelectedKey] = useState<string | null>(null);
  const [pendingBlock, setPendingBlock] = useState(0);
  const userInteractingRef = useRef(false);

  useEffect(() => {
    if (pending) return;
    const first = selectableValues[0] ?? "";
    if (userSelectedKey === queryKey && selectedValue && selectableValues.includes(selectedValue)) return;
    if (selectedValue !== first) setSelectedValue(first);
  }, [pending, selectableValues, userSelectedKey, queryKey, selectedValue]);

  const markUserInteracting = () => {
    userInteractingRef.current = true;
    queueMicrotask(() => {
      userInteractingRef.current = false;
    });
  };

  const onValueChange = (nextValue: string) => {
    if (pending && !userInteractingRef.current) {
      setPendingBlock((count) => count + 1);
      return;
    }
    userInteractingRef.current = false;
    setSelectedValue(nextValue);
    setUserSelectedKey(queryKey);
  };

  const onDialogKeyDown = (event: KeyboardEvent) => {
    if (
      event.key === "ArrowDown" ||
      event.key === "ArrowUp" ||
      event.key === "Home" ||
      event.key === "End" ||
      (event.ctrlKey && (event.key === "n" || event.key === "j" || event.key === "p" || event.key === "k"))
    ) {
      markUserInteracting();
    }
  };

  const onListPointerMove = (event: PointerEvent) => {
    if (event.target instanceof Element && event.target.closest('[cmdk-item]:not([aria-disabled="true"])')) {
      markUserInteracting();
    }
  };

  const isUserSelectedForQuery = userSelectedKey === queryKey && Boolean(selectedValue);
  const value = pending && !isUserSelectedForQuery ? `__pending__:${pendingBlock}` : selectedValue;

  return { value, onValueChange, onDialogKeyDown, onListPointerMove };
}
