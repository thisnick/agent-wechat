import { AlertCircle, ImagePlus, Upload } from "lucide-react";
import { type ChangeEvent, type PointerEvent, useEffect, useId, useRef, useState } from "react";
import { t } from "../i18n.ts";
import { Dialog } from "../primitives/dialog.tsx";
import { ModalHeader } from "../primitives/modal-header.tsx";
import { Spinner } from "../primitives/spinner.tsx";
import { avatarCropEdge, MAX_AVATAR_CROP_EDGE, MAX_PROFILE_IMAGE_BYTES, readableProfileError, renderCroppedImage } from "./profile-helpers.ts";
import "./image-crop-dialog.css";

type CropMode = "avatar" | "cover";

type NaturalSize = { width: number; height: number };

const STAGE_SIZE = {
  avatar: { width: 220, height: 220, outW: MAX_AVATAR_CROP_EDGE, outH: MAX_AVATAR_CROP_EDGE },
  cover: { width: 400, height: 225, outW: 1280, outH: 720 },
} as const;

/**
 * Interactive crop and upload modal for updating either the account's own square avatar
 * or its 16:9 Moments cover photo.
 */
export function ImageCropDialog({
  mode,
  initialSrc,
  onSave,
  onClose,
}: {
  mode: CropMode;
  initialSrc?: string | null;
  onSave: (bytes: Uint8Array, contentType: string, offset?: number) => Promise<void>;
  onClose: () => void;
}) {
  const titleId = useId();
  const closeRef = useRef<HTMLButtonElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);
  const pickedUrlRef = useRef<string | null>(null);
  const dragRef = useRef<{ pointerId: number; startX: number; startY: number; origX: number; origY: number } | null>(null);

  const [usePng, setUsePng] = useState(false);
  const [src, setSrc] = useState<string>(initialSrc ?? "");
  const [hasPickedFile, setHasPickedFile] = useState(false);
  const [natural, setNatural] = useState<NaturalSize | null>(null);
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState("");

  useEffect(
    () => () => {
      if (pickedUrlRef.current) {
        URL.revokeObjectURL(pickedUrlRef.current);
        pickedUrlRef.current = null;
      }
    },
    [],
  );

  const stageSpec = STAGE_SIZE[mode];
  const stageW = stageRef.current?.clientWidth || stageSpec.width;
  const stageH = stageRef.current?.clientHeight || stageSpec.height;

  function clampPan(nextX: number, nextY: number, nextZoom: number, nat: NaturalSize | null): { x: number; y: number } {
    if (!nat) return { x: 0, y: 0 };
    const baseScale = Math.max(stageW / nat.width, stageH / nat.height);
    const drawnW = nat.width * baseScale * nextZoom;
    const drawnH = nat.height * baseScale * nextZoom;
    const maxX = Math.max(0, (drawnW - stageW) / 2);
    const maxY = Math.max(0, (drawnH - stageH) / 2);
    return {
      x: Math.max(-maxX, Math.min(maxX, nextX)),
      y: Math.max(-maxY, Math.min(maxY, nextY)),
    };
  }

  function handleFileChange(event: ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    setError("");
    if (file.size === 0) {
      setError(t("me.errInvalidImage"));
      return;
    }
    if (file.size > MAX_PROFILE_IMAGE_BYTES) {
      setError(t("me.errImageTooLarge"));
      return;
    }
    const nextUrl = URL.createObjectURL(file);
    if (pickedUrlRef.current) URL.revokeObjectURL(pickedUrlRef.current);
    pickedUrlRef.current = nextUrl;
    setNatural(null);
    setZoom(1);
    setPan({ x: 0, y: 0 });
    setUsePng(mode === "avatar" && file.type === "image/png");
    setSrc(nextUrl);
    setHasPickedFile(true);
  }

  function handleZoomChange(nextZoom: number) {
    setZoom(nextZoom);
    setPan((prev) => clampPan(prev.x, prev.y, nextZoom, natural));
  }

  function handlePointerDown(event: PointerEvent<HTMLDivElement>) {
    if (!natural || !hasPickedFile || uploading) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = { pointerId: event.pointerId, startX: event.clientX, startY: event.clientY, origX: pan.x, origY: pan.y };
    setDragging(true);
  }

  function handlePointerMove(event: PointerEvent<HTMLDivElement>) {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    const next = clampPan(drag.origX + (event.clientX - drag.startX), drag.origY + (event.clientY - drag.startY), zoom, natural);
    setPan(next);
  }

  function handlePointerUp(event: PointerEvent<HTMLDivElement>) {
    if (dragRef.current?.pointerId !== event.pointerId) return;
    dragRef.current = null;
    setDragging(false);
  }

  async function handleSubmit() {
    const img = imgRef.current;
    if (!img || !natural || !hasPickedFile) return;
    setUploading(true);
    setError("");
    try {
      // Zoom narrows the selected source area. Do not enlarge a small crop.
      const edge = avatarCropEdge(natural.width, natural.height, zoom, stageSpec.outW);
      const blob = await renderCroppedImage(img, {
        format: usePng ? "image/png" : "image/jpeg",
        stageWidth: stageW,
        stageHeight: stageH,
        outputWidth: mode === "avatar" ? edge : stageSpec.outW,
        outputHeight: mode === "avatar" ? edge : stageSpec.outH,
        zoom,
        panX: pan.x,
        panY: pan.y,
      });
      await onSave(new Uint8Array(await blob.arrayBuffer()), blob.type, mode === "cover" ? 0 : undefined);
      onClose();
    } catch (cause) {
      setError(readableProfileError(cause));
    } finally {
      setUploading(false);
    }
  }

  const baseScale = natural ? Math.max(stageW / natural.width, stageH / natural.height) : 1;
  const imgW = natural ? natural.width * baseScale * zoom : 0;
  const imgH = natural ? natural.height * baseScale * zoom : 0;
  const title = mode === "avatar" ? t("me.avatarDialogTitle") : t("me.coverDialogTitle");
  const submitLabel = mode === "avatar" ? t("me.uploadAvatar") : t("me.uploadCover");
  const canDrag = Boolean(natural && hasPickedFile && !uploading);

  return (
    <Dialog
      className="profile-crop-dialog"
      size="md"
      labelledBy={titleId}
      busy={uploading}
      closeDisabled={uploading}
      closeOnBackdrop={!uploading}
      initialFocusRef={closeRef}
      onClose={onClose}
    >
      <ModalHeader title={title} titleId={titleId} onClose={onClose} closeLabel={t("me.closeDialog")} closeDisabled={uploading} closeButtonRef={closeRef} />

      <div className="profile-crop-body" aria-busy={uploading}>
        <div
          ref={stageRef}
          className={`profile-crop-stage is-${mode}${canDrag ? " is-draggable" : ""}${dragging ? " is-dragging" : ""}`}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
        >
          {src ? (
            <img
              ref={imgRef}
              className="profile-crop-img"
              src={src}
              alt={mode === "avatar" ? t("me.avatarPreviewAlt") : t("me.coverPreviewAlt")}
              draggable={false}
              style={
                natural
                  ? {
                      width: `${imgW}px`,
                      height: `${imgH}px`,
                      transform: `translate(calc(-50% + ${pan.x}px), calc(-50% + ${pan.y}px))`,
                    }
                  : { opacity: 0 }
              }
              onLoad={(event) => {
                const el = event.currentTarget;
                setNatural({ width: el.naturalWidth, height: el.naturalHeight });
                setPan({ x: 0, y: 0 });
              }}
              onError={() => {
                setNatural(null);
                setError(t("me.errInvalidImage"));
              }}
            />
          ) : (
            <div className="profile-crop-stage-empty">
              <ImagePlus size={26} strokeWidth={1.6} aria-hidden="true" />
              <span>{t("me.chooseImagePrompt")}</span>
            </div>
          )}
        </div>

        <div className="profile-crop-controls">
          <div className="profile-crop-pick-row">
            <label className={`profile-crop-file-label${uploading ? " is-disabled" : ""}`}>
              <Upload size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>{hasPickedFile ? t("me.chooseAnotherImage") : t("me.chooseImage")}</span>
              <input
                type="file"
                className="profile-crop-file-input"
                accept="image/jpeg,image/png,image/webp,image/gif"
                disabled={uploading}
                onChange={handleFileChange}
              />
            </label>
            <span className="profile-crop-hint">{mode === "avatar" ? t("me.avatarSpecHint") : t("me.imageSpecHint")}</span>
          </div>

          {natural && hasPickedFile && (
            <label className="profile-crop-slider">
              <span>{t("me.zoom")}</span>
              <input
                type="range"
                min={100}
                max={250}
                value={Math.round(zoom * 100)}
                disabled={uploading}
                onChange={(event) => handleZoomChange(Number(event.target.value) / 100)}
              />
              <span className="profile-crop-slider-val">{zoom.toFixed(2)}×</span>
            </label>
          )}
        </div>

        {error && (
          <div className="profile-crop-error" role="alert">
            <AlertCircle size={15} strokeWidth={1.8} aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        <div className="profile-crop-footer">
          <button type="button" className="profile-crop-btn is-secondary" disabled={uploading} onClick={onClose}>
            {t("me.cancel")}
          </button>
          <button type="button" className="profile-crop-btn is-primary" disabled={uploading || !natural || !hasPickedFile} onClick={() => void handleSubmit()}>
            {uploading && <Spinner size="sm" />}
            <span>{uploading ? t("me.uploading") : submitLabel}</span>
          </button>
        </div>
      </div>
    </Dialog>
  );
}
