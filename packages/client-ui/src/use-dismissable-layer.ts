import { useEffect, useRef, type RefObject } from "react";

type BrowserCloseWatcher = {
  addEventListener: (type: "close" | "cancel", listener: (event: Event) => void) => void;
  destroy: () => void;
};

type CloseWatcherConstructor = new () => BrowserCloseWatcher;

/** Return the browser's `CloseWatcher` constructor when available (e.g. Chrome / Android Chrome). */
export function getCloseWatcherConstructor(): CloseWatcherConstructor | null {
  if (typeof window === "undefined") return null;
  const ctor = (window as Window & { CloseWatcher?: CloseWatcherConstructor }).CloseWatcher;
  return typeof ctor === "function" ? ctor : null;
}

export type DismissableLayerOptions = {
  /** Return `true` when an event target is inside the open layer (or its trigger) and should not dismiss it. */
  isInside: (target: Node | null) => boolean;
  /** Called once when the layer should dismiss (outside tap/click, Escape, Android Back, fullscreen change, or history pop). */
  onDismiss: () => void;
  /** Optional hook called when dismissed specifically by Escape / Back (e.g. to restore focus to the trigger). */
  onEscapeDismiss?: () => void;
};

/**
 * Shared dismissal lifecycle for floating app menus and popovers.
 *
 * Dismisses reliably on mobile touch and desktop via:
 * - capture-phase `pointerdown` outside the layer (so taps on `<video>` or overlays still dismiss);
 * - capture-phase `Escape` (stopping propagation so enclosing dialogs/lightboxes stay open);
 * - `CloseWatcher` when available so Android Back closes the menu first without navigating away;
 * - `fullscreenchange` (entering or leaving video fullscreen closes any open app menu);
 * - `popstate` (history navigation closes any open app menu).
 */
export function useDismissableLayer(open: boolean, options: DismissableLayerOptions): void {
  const optionsRef = useRef(options);
  optionsRef.current = options;

  useEffect(() => {
    if (!open) return;
    let dismissed = false;
    const closeOnce = (viaEscape = false) => {
      if (dismissed) return;
      dismissed = true;
      if (viaEscape && optionsRef.current.onEscapeDismiss) {
        optionsRef.current.onEscapeDismiss();
      } else {
        optionsRef.current.onDismiss();
      }
    };

    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!optionsRef.current.isInside(target)) {
        closeOnce(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      closeOnce(true);
    };
    const onExternalDismiss = () => closeOnce(false);

    let watcher: BrowserCloseWatcher | null = null;
    const CloseWatcherCtor = getCloseWatcherConstructor();
    if (CloseWatcherCtor) {
      try {
        watcher = new CloseWatcherCtor();
        watcher.addEventListener("close", () => closeOnce(true));
      } catch {
        watcher = null;
      }
    }

    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("fullscreenchange", onExternalDismiss);
    window.addEventListener("popstate", onExternalDismiss);
    return () => {
      watcher?.destroy();
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("fullscreenchange", onExternalDismiss);
      window.removeEventListener("popstate", onExternalDismiss);
    };
  }, [open]);
}

/**
 * Manages focus, fullscreen teardown, and layered Escape / Android Back dismissal
 * for a non-modal `<dialog open>` lightbox without using `dialog.showModal()`.
 *
 * Layered dismissal order:
 * 1. If a native `<video>` popup menu (`⋮` overflow) is open, Chrome's own popup watcher sits
 *    above ours and closes ONLY the menu.
 * 2. If a video inside the lightbox is in native fullscreen, exit fullscreen ONLY and re-arm
 *    the watcher instead of closing the lightbox.
 * 3. Otherwise close the lightbox.
 */
export function useLightboxLifecycle(isOpen: boolean, dialogRef: RefObject<HTMLDialogElement | null>, onClose: () => void): void {
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!isOpen) return;
    let disposed = false;
    let lastFullscreenExitAt = 0;
    let wasInFullscreen = Boolean(document.fullscreenElement);
    let watcher: BrowserCloseWatcher | null = null;
    let closeWatcherActive = false;

    const target = dialogRef.current;
    const focused = document.activeElement;
    if (target && !target.contains(document.activeElement) && typeof target.focus === "function") {
      target.focus({ preventScroll: true });
    }

    const CloseWatcherCtor = getCloseWatcherConstructor();
    const handleDismissSignal = () => {
      if (disposed) return;
      if (document.fullscreenElement) {
        void document.exitFullscreen?.().catch(() => {});
        armWatcher();
        return;
      }
      if (performance.now() - lastFullscreenExitAt < 250) {
        armWatcher();
        return;
      }
      onCloseRef.current();
    };
    const armWatcher = () => {
      watcher?.destroy();
      watcher = null;
      closeWatcherActive = false;
      if (disposed || !CloseWatcherCtor) return;
      try {
        watcher = new CloseWatcherCtor();
        watcher.addEventListener("close", handleDismissSignal);
        closeWatcherActive = true;
      } catch {
        watcher = null;
        closeWatcherActive = false;
      }
    };
    armWatcher();

    const onFullscreenChange = () => {
      const nowInFullscreen = Boolean(document.fullscreenElement);
      if (wasInFullscreen && !nowInFullscreen) {
        lastFullscreenExitAt = performance.now();
        armWatcher();
      }
      wasInFullscreen = nowInFullscreen;
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (document.fullscreenElement) {
        event.preventDefault();
        void document.exitFullscreen?.().catch(() => {});
        return;
      }
      if (performance.now() - lastFullscreenExitAt < 250) return;
      if (closeWatcherActive) return;
      event.preventDefault();
      onCloseRef.current();
    };

    document.addEventListener("fullscreenchange", onFullscreenChange);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      disposed = true;
      watcher?.destroy();
      document.removeEventListener("fullscreenchange", onFullscreenChange);
      window.removeEventListener("keydown", onKeyDown);
      if (document.fullscreenElement && target?.contains(document.fullscreenElement)) {
        void document.exitFullscreen?.().catch(() => {});
      }
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, [isOpen, dialogRef]);
}
