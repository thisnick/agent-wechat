import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import {
  TransformComponent,
  TransformWrapper,
  useControls,
  useTransformComponent,
  type ReactZoomPanPinchContextState,
  type ReactZoomPanPinchRef,
} from "react-zoom-pan-pinch";
import { t } from "./i18n.ts";
import { mediaSwipeDirection } from "./media-swipe.ts";
import { requestVideoFullscreen } from "./streaming-video.tsx";
import { Button } from "./ui.tsx";

export type MediaLightboxProps<T> = {
  open: boolean;
  items: readonly T[];
  index: number;
  getKey: (item: T) => string;
  isImage: (item: T) => boolean;
  getItemLabel: (item: T, position: number) => string;
  headerInfo: ReactNode;
  headerTools?: ReactNode;
  renderStage: (item: T) => ReactNode;
  renderThumbnail: (item: T, position: number) => ReactNode;
  filmstripLeading?: ReactNode;
  canPrevious: boolean;
  canNext: boolean;
  busy?: boolean;
  error?: string;
  onMove: (direction: -1 | 1) => void;
  onSelect: (index: number) => void;
  onClose: () => void;
};

/**
 * Reusable modal media lightbox with animated zoom/pan, keyboard navigation,
 * touch swipe, filmstrip thumbnails and native video playback support.
 */
export function MediaLightbox<T>({
  open,
  items,
  index,
  getKey,
  isImage,
  getItemLabel,
  headerInfo,
  headerTools,
  renderStage,
  renderThumbnail,
  filmstripLeading,
  canPrevious,
  canNext,
  busy = false,
  error = "",
  onMove,
  onSelect,
  onClose,
}: MediaLightboxProps<T>) {
  const reducedMotion = useReducedMotion();
  const animationTime = reducedMotion ? 0 : 220;
  const dialog = useRef<HTMLDialogElement>(null);
  const transform = useRef<ReactZoomPanPinchRef>(null);
  const thumbnails = useRef<HTMLDivElement>(null);
  const current = open && index >= 0 && index < items.length ? items[index] : undefined;
  const isOpen = Boolean(current);
  const currentKey = current ? getKey(current) : "";
  const image = current ? isImage(current) : false;
  const showArrows = items.length > 1 || canPrevious || canNext;
  const showFilmstrip = items.length > 1 || Boolean(filmstripLeading);

  useEffect(() => {
    if (!currentKey) return;
    thumbnails.current?.querySelector('[aria-current="true"]')?.scrollIntoView({ block: "nearest", inline: "center" });
  }, [currentKey]);

  useEffect(() => {
    if (!isOpen) return;
    const target = dialog.current;
    const focused = document.activeElement;
    target?.showModal();
    return () => {
      target?.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, [isOpen]);

  if (!current) return null;

  return createPortal(
    <dialog
      ref={dialog}
      className="photo-viewer"
      aria-label={t("photoViewer.mediaViewer")}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      onKeyDown={(event) => {
        // Native video controls use arrow keys for seeking.
        if (event.target instanceof HTMLVideoElement) return;
        if (event.ctrlKey || event.metaKey || event.altKey) return;
        if (image && ["+", "=", "-", "0"].includes(event.key)) {
          event.preventDefault();
          if (event.key === "0") void transform.current?.resetTransform(animationTime);
          else if (event.key === "-") void transform.current?.zoomOut(0.5, animationTime);
          else void transform.current?.zoomIn(0.5, animationTime);
        }
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
          event.preventDefault();
          onMove(event.key === "ArrowLeft" ? -1 : 1);
        }
      }}
    >
      <TransformWrapper
        ref={transform}
        disabled={!image}
        minScale={1}
        maxScale={4}
        centerOnInit
        centerZoomedOut
        smooth={!reducedMotion}
        doubleClick={{ disabled: true }}
        zoomAnimation={{ disabled: reducedMotion, animationTime }}
        autoAlignment={{
          animationTime,
          velocityAlignmentTime: animationTime,
        }}
        velocityAnimation={{ disabled: reducedMotion }}
        panning={{ allowRightClickPan: false }}
      >
        <ResetPhotoZoom resetKey={currentKey} />
        <div className="photo-viewer-head">
          <div className="photo-viewer-info">{headerInfo}</div>
          <div className="photo-viewer-tools">
            {image ? (
              <PhotoZoomControls animationTime={animationTime} />
            ) : (
              <Button icon="maximize" label={t("media.fullscreen")} onClick={() => requestVideoFullscreen(dialog.current?.querySelector("video") ?? null)} />
            )}
            {headerTools}
            <Button icon="close" label={t("photoViewer.closeViewer")} onClick={onClose} />
          </div>
        </div>
        <div className={`photo-viewer-body${showArrows ? " has-arrows" : ""}`}>
          <PhotoCanvas image={image} animationTime={animationTime} navigate={onMove}>
            {renderStage(current)}
          </PhotoCanvas>
          {showArrows && (
            <>
              <Button icon="back" label={t("photoViewer.previousItem")} disabled={!canPrevious || busy} onClick={() => onMove(-1)} className="photo-previous" />
              <Button icon="chevron" label={t("photoViewer.nextItem")} disabled={!canNext || busy} onClick={() => onMove(1)} className="photo-next" />
            </>
          )}
        </div>
        {showFilmstrip && (
          <div ref={thumbnails} className="photo-thumbnails" aria-label={t("photoViewer.mediaThumbnails")}>
            {filmstripLeading}
            {items.map((item, position) => (
              <button
                key={getKey(item)}
                type="button"
                className="photo-thumbnail"
                aria-label={getItemLabel(item, position)}
                aria-current={position === index ? "true" : undefined}
                onClick={() => onSelect(position)}
              >
                {renderThumbnail(item, position)}
              </button>
            ))}
          </div>
        )}
        {error && (
          <p className="photo-viewer-error" role="status">
            {error}
          </p>
        )}
      </TransformWrapper>
    </dialog>,
    document.body,
  );
}

const zoomScale = ({ state }: ReactZoomPanPinchContextState) => state.scale;
const isZoomed = ({ state }: ReactZoomPanPinchContextState) => state.scale > 1.001;

function PhotoZoomControls({ animationTime }: { animationTime: number }) {
  const scale = useTransformComponent(zoomScale);
  const { zoomIn, zoomOut, resetTransform } = useControls();
  return (
    <>
      <Button icon="reset-zoom" label={t("photoViewer.resetZoom")} onClick={() => void resetTransform(animationTime)} />
      <Button icon="zoom-out" label={t("photoViewer.zoomOut")} disabled={scale <= 1.001} onClick={() => void zoomOut(0.5, animationTime)} />
      <span className="photo-zoom-level" aria-label={t("photoViewer.zoomLevel")}>
        {Math.round(scale * 100)}%
      </span>
      <Button icon="zoom-in" label={t("photoViewer.zoom")} disabled={scale >= 3.999} onClick={() => void zoomIn(0.5, animationTime)} />
    </>
  );
}

function ResetPhotoZoom({ resetKey }: { resetKey: string }) {
  // The controls belong to this wrapper for its lifetime. Reset only when the
  // selected item changes, not when cached media or history is refreshed.
  const reset = useRef(useControls().resetTransform);
  useLayoutEffect(() => {
    if (resetKey) void reset.current(0);
  }, [resetKey]);
  return null;
}

function PhotoCanvas({
  image,
  animationTime,
  navigate,
  children,
}: {
  image: boolean;
  animationTime: number;
  navigate: (direction: -1 | 1) => void;
  children: ReactNode;
}) {
  const zoomed = useTransformComponent(isZoomed);
  const { state, resetTransform, zoomToPoint } = useControls();
  const gesture = useRef<{
    id: number;
    x: number;
    y: number;
    moved: boolean;
    cancelled: boolean;
    pointerType: string;
    startedAt: number;
    scale: number;
  } | null>(null);
  function moved(event: ReactPointerEvent<HTMLDivElement>) {
    const start = gesture.current;
    if (start && (event.pointerId !== start.id || Math.hypot(event.clientX - start.x, event.clientY - start.y) > 5)) start.moved = true;
  }
  function toggle(clientX: number, clientY: number) {
    if (state.scale > 1.001) void resetTransform(animationTime);
    else void zoomToPoint(2, clientX, clientY, animationTime);
  }
  return (
    <TransformComponent
      wrapperClass={`photo-stage${image ? " photo-image-stage" : ""}${zoomed ? " is-zoomed" : ""}`}
      contentClass="photo-transform"
      wrapperProps={{
        tabIndex: image ? 0 : undefined,
        "aria-label": image ? t("photoViewer.imageCanvas") : undefined,
        onPointerDown: (event) => {
          // Leave native video controls, buttons and links to their own gestures.
          if ((event.target as Element).closest("video, button, a, input, select")) {
            gesture.current = null;
            return;
          }
          if (!event.isPrimary) {
            if (gesture.current) {
              gesture.current.moved = true;
              gesture.current.cancelled = true;
            }
          } else
            gesture.current = {
              id: event.pointerId,
              x: event.clientX,
              y: event.clientY,
              moved: false,
              cancelled: false,
              pointerType: event.pointerType,
              startedAt: event.timeStamp,
              scale: state.scale,
            };
        },
        onPointerMove: moved,
        onPointerUp: (event) => {
          moved(event);
          const start = gesture.current;
          if (!start || start.id !== event.pointerId) return;
          const direction = mediaSwipeDirection({
            pointerType: start.pointerType,
            startX: start.x,
            startY: start.y,
            endX: event.clientX,
            endY: event.clientY,
            elapsed: event.timeStamp - start.startedAt,
            startScale: start.scale,
            endScale: state.scale,
            cancelled: start.cancelled,
          });
          if (direction) {
            start.moved = true;
            navigate(direction);
          }
        },
        onPointerCancel: () => {
          if (gesture.current) {
            gesture.current.moved = true;
            gesture.current.cancelled = true;
          }
        },
        onDragStart: (event) => {
          if (image) event.preventDefault();
        },
        onClick: (event) => {
          if (image && event.button === 0 && !gesture.current?.moved && event.target instanceof HTMLImageElement) toggle(event.clientX, event.clientY);
        },
        onKeyDown: (event) => {
          if (!image || event.target !== event.currentTarget || !["Enter", " "].includes(event.key)) return;
          event.preventDefault();
          const bounds = event.currentTarget.getBoundingClientRect();
          toggle(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
        },
      }}
    >
      {children}
    </TransformComponent>
  );
}

function useReducedMotion() {
  const [reduced, setReduced] = useState(() => matchMedia("(prefers-reduced-motion: reduce)").matches);
  useEffect(() => {
    const query = matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setReduced(query.matches);
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  return reduced;
}
