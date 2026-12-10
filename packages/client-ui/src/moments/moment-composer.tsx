import { NATIVE_MAX_SOURCE_BYTES, type NativeContact, type NativeContactLabel } from "@agent-wechat/shared";
import { AlertCircle, Film, Image, Link2, Loader2, Newspaper, Type, X } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import type { Connection } from "../connection.ts";
import { isSavedGroupContact } from "../group-creation.ts";
import { t } from "../i18n.ts";
import type { Account } from "../session.ts";
import { MomentAdvancedDisclosure, MomentPhotoStrip, MomentShareFields, MomentVideoPicker } from "./moment-composer-fields.tsx";
import {
  MomentMentionChips,
  MomentMentionsPanel,
  MomentMentionsTrigger,
  MomentPostRecoveryBanner,
  MomentVisibilityPanel,
  MomentVisibilityTrigger,
} from "./moment-composer-pickers.tsx";
import {
  addComposerPhotos,
  buildMomentPostRequest,
  createComposerDraft,
  isAdvancedPayloadActive,
  isComposerDraftDirty,
  liveComposerValidationError,
  MAX_MOMENT_PHOTO_BYTES,
  MAX_MOMENT_PHOTOS,
  toggleMention,
  validateComposerDraft,
  validateVideoDuration,
  type MomentComposerDraft,
  type MomentComposerKind,
  type MomentComposerPhoto,
  type MomentComposerPrefill,
} from "./moment-composer-state.ts";
import type { MomentPostController, MomentPostSubmission } from "./moment-post-store.ts";

const KIND_TABS: readonly { kind: MomentComposerKind; icon: typeof Type }[] = [
  { kind: "text", icon: Type },
  { kind: "images", icon: Image },
  { kind: "video", icon: Film },
  { kind: "link", icon: Link2 },
  { kind: "article", icon: Newspaper },
];

function kindTabLabel(kind: MomentComposerKind): string {
  switch (kind) {
    case "text":
      return t("moments.composerKindText");
    case "images":
      return t("moments.composerKindImages");
    case "video":
      return t("moments.composerKindVideo");
    case "link":
      return t("moments.composerKindLink");
    case "article":
      return t("moments.composerKindArticle");
  }
}

const VIDEO_PROBE_TIMEOUT_MS = 3000;

function probeVideoDuration(previewUrl: string): Promise<number | null> {
  return new Promise((resolve) => {
    const video = document.createElement("video");
    video.preload = "metadata";
    video.muted = true;
    let settled = false;
    const finish = (duration: number | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      video.onloadedmetadata = null;
      video.onerror = null;
      video.removeAttribute("src");
      video.load();
      resolve(duration);
    };
    const timer = setTimeout(() => finish(null), VIDEO_PROBE_TIMEOUT_MS);
    video.onloadedmetadata = () => {
      finish(Number.isFinite(video.duration) && video.duration > 0 ? video.duration : null);
    };
    video.onerror = () => {
      finish(null);
    };
    video.src = previewUrl;
  });
}

function buildSubmission(draft: MomentComposerDraft): { ok: true; submission: MomentPostSubmission } | { ok: false; error: string } {
  const checked = validateComposerDraft(draft);
  if (!checked.ok) return checked;
  if (checked.mode === "advanced") {
    return { ok: true, submission: { kind: "direct", request: checked.request } };
  }

  if (draft.kind === "images") {
    return {
      ok: true,
      submission: {
        kind: "with_uploads",
        contentKind: "images",
        files: draft.photos.map((photo, index) => ({
          file: photo.file,
          name: photo.name,
          contentType: photo.file.type || "image/jpeg",
          fallbackName: `photo-${index + 1}.jpg`,
        })),
        buildRequest: (sources) => {
          const built = buildMomentPostRequest(draft, { photoSources: sources });
          if (!built.ok) throw new Error(built.error);
          return built.request;
        },
      },
    };
  }

  if (draft.kind === "video" && draft.video) {
    const video = draft.video;
    return {
      ok: true,
      submission: {
        kind: "with_uploads",
        contentKind: "video",
        files: [
          {
            file: video.file,
            name: video.name,
            contentType: video.file.type || "video/mp4",
            fallbackName: "moment-video.mp4",
          },
        ],
        buildRequest: ([source]) => {
          const built = buildMomentPostRequest(draft, { videoSource: source });
          if (!built.ok) throw new Error(built.error);
          return built.request;
        },
      },
    };
  }

  if ((draft.kind === "link" || draft.kind === "article") && draft.cover.mode === "file") {
    const cover = draft.cover;
    return {
      ok: true,
      submission: {
        kind: "with_uploads",
        contentKind: draft.kind,
        files: [
          {
            file: cover.file,
            name: cover.name,
            contentType: cover.file.type || "image/jpeg",
            fallbackName: "moment-cover.jpg",
          },
        ],
        buildRequest: ([coverSource]) => {
          const built = buildMomentPostRequest(draft, { coverSource });
          if (!built.ok) throw new Error(built.error);
          return built.request;
        },
      },
    };
  }

  const built = buildMomentPostRequest(draft);
  if (!built.ok) return built;
  return { ok: true, submission: { kind: "direct", request: built.request } };
}

/** Manages composer draft state, object URL lifetimes, and pre-upload video duration probing. */
function useMomentComposerDraft(prefill: MomentComposerPrefill | undefined, postController: MomentPostController) {
  const [draft, setDraft] = useState<MomentComposerDraft>(() => createComposerDraft(prefill));
  const [localError, setLocalError] = useState("");
  const videoProbeGen = useRef(0);
  const ownedUrls = useRef(new Set<string>());

  function trackUrl(file: File): string {
    const url = URL.createObjectURL(file);
    ownedUrls.current.add(url);
    return url;
  }

  function revokeUrl(url: string | undefined | null) {
    if (url && ownedUrls.current.delete(url)) URL.revokeObjectURL(url);
  }

  useEffect(
    () => () => {
      for (const url of ownedUrls.current) URL.revokeObjectURL(url);
      ownedUrls.current.clear();
    },
    [],
  );

  function addPhotos(fileList: FileList) {
    setLocalError("");
    postController.clearError();
    const incoming: MomentComposerPhoto[] = Array.from(fileList).map((file) => ({
      id: crypto.randomUUID(),
      file,
      previewUrl: trackUrl(file),
      name: file.name || "photo.jpg",
      size: file.size,
    }));
    const result = addComposerPhotos(draft.photos, incoming);
    for (const rejected of result.rejected) revokeUrl(rejected.previewUrl);
    setDraft((prev) => ({ ...prev, photos: result.next }));
    if (result.oversized > 0) setLocalError(t("moments.fileTooLarge"));
    else if (result.truncated > 0) setLocalError(t("moments.composerPhotosTooMany", { max: MAX_MOMENT_PHOTOS }));
  }

  function removePhoto(photoId: string) {
    setLocalError("");
    const target = draft.photos.find((photo) => photo.id === photoId);
    if (target) revokeUrl(target.previewUrl);
    setDraft((prev) => ({ ...prev, photos: prev.photos.filter((photo) => photo.id !== photoId) }));
  }

  function selectVideo(file: File) {
    setLocalError("");
    postController.clearError();
    if (file.size <= 0 || file.size > NATIVE_MAX_SOURCE_BYTES) {
      setLocalError(t("moments.fileTooLarge"));
      return;
    }
    revokeUrl(draft.video?.previewUrl);
    const previewUrl = trackUrl(file);
    const gen = ++videoProbeGen.current;
    setDraft((prev) => ({
      ...prev,
      video: { file, previewUrl, name: file.name || "video.mp4", size: file.size, durationSeconds: null, checking: true, durationError: null },
    }));
    void probeVideoDuration(previewUrl).then((seconds) => {
      if (gen !== videoProbeGen.current) return;
      const checked = validateVideoDuration(seconds);
      setDraft((prev) => {
        if (!prev.video || prev.video.previewUrl !== previewUrl) return prev;
        return {
          ...prev,
          video: { ...prev.video, checking: false, durationSeconds: seconds, durationError: checked.ok ? null : checked.message },
        };
      });
    });
  }

  function removeVideo() {
    videoProbeGen.current += 1;
    revokeUrl(draft.video?.previewUrl);
    setLocalError("");
    setDraft((prev) => ({ ...prev, video: null }));
  }

  function setCoverFile(file: File) {
    setLocalError("");
    if (file.size <= 0 || file.size > MAX_MOMENT_PHOTO_BYTES) {
      setLocalError(t("moments.fileTooLarge"));
      return;
    }
    if (draft.cover.mode === "file") revokeUrl(draft.cover.previewUrl);
    const previewUrl = trackUrl(file);
    setDraft((prev) => ({ ...prev, cover: { mode: "file", file, previewUrl, name: file.name || "cover.jpg", size: file.size } }));
  }

  function setCoverMode(mode: "none" | "upload" | "url") {
    setLocalError("");
    if (draft.cover.mode === "file") revokeUrl(draft.cover.previewUrl);
    setDraft((prev) => ({
      ...prev,
      cover: mode === "url" ? { mode: "url", url: prev.cover.mode === "url" ? prev.cover.url : "" } : { mode: "none" },
    }));
  }

  return { draft, setDraft, localError, setLocalError, addPhotos, removePhoto, selectVideo, removeVideo, setCoverFile, setCoverMode };
}

/**
 * Route-independent modal `<dialog>` Moments composer supporting Text, Photos (1-9),
 * Video (1-30s), Link, Article, and collapsed Advanced JSON payloads with durable
 * `moment_post` receipts, Visibility, and Mentions.
 */
export function MomentComposerDialog({
  connection,
  accountId,
  account,
  contacts,
  postController,
  prefill,
  onOpenOwnAlbum,
  onClose,
}: {
  connection: Connection;
  accountId: string;
  account: Account | undefined;
  contacts: readonly NativeContact[];
  postController: MomentPostController;
  prefill?: MomentComposerPrefill;
  onOpenOwnAlbum: () => void;
  onClose: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const headingId = useId();
  const { draft, setDraft, localError, setLocalError, addPhotos, removePhoto, selectVideo, removeVideo, setCoverFile, setCoverMode } = useMomentComposerDraft(
    prefill,
    postController,
  );
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [openPicker, setOpenPicker] = useState<"visibility" | "mentions" | null>(null);
  const [labels, setLabels] = useState<NativeContactLabel[]>([]);
  const postState = useSyncExternalStore(postController.subscribe, postController.snapshot);

  const friends = useMemo(() => contacts.filter((contact) => isSavedGroupContact(contact, account?.ownUsername)), [contacts, account?.ownUsername]);
  const hasRecovery = postState.receipt?.state === "needs_review" || postState.receipt?.state === "uncertain";
  const advancedActive = isAdvancedPayloadActive(draft);

  useEffect(() => {
    if (advancedActive || postState.busy) setOpenPicker(null);
  }, [advancedActive, postState.busy]);

  useEffect(() => {
    if (draft.visibilityKind === "only_me" && openPicker === "mentions") setOpenPicker(null);
  }, [draft.visibilityKind, openPicker]);

  useEffect(() => {
    const dialog = dialogRef.current;
    const focused = document.activeElement;
    dialog?.showModal();
    return () => {
      dialog?.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);

  useEffect(() => {
    const abort = new AbortController();
    void connection.session.client
      .contactLabels(accountId, abort.signal)
      .then((list) => {
        if (!abort.signal.aborted) setLabels(list.items);
      })
      .catch(() => {});
    return () => abort.abort();
  }, [connection, accountId]);

  function requestClose() {
    if (postState.busy) return;
    if (isComposerDraftDirty(draft) && !hasRecovery) {
      setConfirmDiscard(true);
      return;
    }
    onClose();
  }

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    if (postState.busy || hasRecovery) return;
    setLocalError("");
    postController.clearError();
    const built = buildSubmission(draft);
    if (!built.ok) {
      setLocalError(built.error);
      return;
    }
    const outcome = await postController.submit(built.submission);
    if (outcome.ok) onClose();
  }

  const validation = validateComposerDraft(draft);
  const canSubmit = validation.ok && !postState.busy && !hasRecovery;
  const statusText = postState.uploadProgress
    ? postState.uploadProgress.total > 1
      ? t("moments.composerUploadingProgress", { uploaded: postState.uploadProgress.uploaded, total: postState.uploadProgress.total })
      : t("moments.composerUploading")
    : postState.receipt?.phase === "uploading" && (postState.receipt.media ?? 0) > 0
      ? t("moments.composerUploadingProgress", { uploaded: postState.receipt.uploaded ?? 0, total: postState.receipt.media ?? 1 })
      : t("moments.composerPublishing");
  const errorText = localError || (!hasRecovery ? postState.error : "") || liveComposerValidationError(draft);

  return createPortal(
    <dialog
      ref={dialogRef}
      className="modal moments-composer-modal"
      aria-labelledby={headingId}
      onMouseDown={(event) => {
        if (event.target === dialogRef.current) requestClose();
      }}
      onCancel={(event) => {
        event.preventDefault();
        requestClose();
      }}
    >
      <header className="moments-composer-head">
        <h2 id={headingId}>{draft.fromShare ? t("moments.composerShareTitle") : t("moments.composerTitle")}</h2>
        <button type="button" className="moments-icon-btn" aria-label={t("moments.composerClose")} disabled={postState.busy} onClick={requestClose}>
          <X size={18} strokeWidth={1.8} />
        </button>
      </header>

      <form className="moments-composer-form" onSubmit={(event) => void handleSubmit(event)}>
        <div className="moments-composer-body">
          {hasRecovery && postState.receipt && (
            <MomentPostRecoveryBanner
              receipt={postState.receipt}
              busy={postState.busy}
              canOpenAlbum={Boolean(account?.ownUsername)}
              onOpenAlbum={() => {
                onClose();
                onOpenOwnAlbum();
              }}
              onCheckStatus={() => {
                void postController.checkStatus().then((outcome) => {
                  if (outcome.ok) onClose();
                });
              }}
              onDismiss={() => postController.dismiss()}
            />
          )}

          <div className={`moments-kind-tabs${advancedActive ? " is-dimmed" : ""}`} role="tablist" aria-label={t("moments.composerKindLabel")}>
            {KIND_TABS.map(({ kind, icon: KindIcon }) => {
              const active = draft.kind === kind;
              return (
                <button
                  key={kind}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  className={`moments-kind-tab${active ? " is-active" : ""}`}
                  disabled={postState.busy || advancedActive}
                  onClick={() => {
                    setLocalError("");
                    setDraft((prev) => ({ ...prev, kind }));
                  }}
                >
                  <KindIcon size={14} strokeWidth={1.8} aria-hidden="true" />
                  <span>{kindTabLabel(kind)}</span>
                </button>
              );
            })}
          </div>

          <div className={`moments-composer-stage${advancedActive ? " is-dimmed" : ""}`}>
            <textarea
              className="moments-composer-textarea"
              rows={draft.kind === "text" ? 4 : 3}
              value={draft.text}
              disabled={postState.busy || advancedActive}
              placeholder={draft.kind === "text" ? t("moments.composerTextPlaceholder") : t("moments.composerCaptionPlaceholder")}
              aria-label={draft.kind === "text" ? t("moments.composerTextPlaceholder") : t("moments.composerCaptionPlaceholder")}
              onChange={(event) => {
                setLocalError("");
                setDraft((prev) => ({ ...prev, text: event.target.value }));
              }}
            />

            {draft.kind === "images" && (
              <MomentPhotoStrip photos={draft.photos} disabled={postState.busy || advancedActive} onAddFiles={addPhotos} onRemove={removePhoto} />
            )}

            {draft.kind === "video" && (
              <MomentVideoPicker video={draft.video} disabled={postState.busy || advancedActive} onSelectFile={selectVideo} onRemove={removeVideo} />
            )}

            {(draft.kind === "link" || draft.kind === "article") && (
              <MomentShareFields
                kind={draft.kind}
                title={draft.title}
                url={draft.url}
                accountName={draft.accountName}
                cover={draft.cover}
                disabled={postState.busy || advancedActive}
                onTitleChange={(title) => {
                  setLocalError("");
                  setDraft((prev) => ({ ...prev, title }));
                }}
                onUrlChange={(url) => {
                  setLocalError("");
                  setDraft((prev) => ({ ...prev, url }));
                }}
                onAccountNameChange={(accountName) => setDraft((prev) => ({ ...prev, accountName }))}
                onCoverModeChange={setCoverMode}
                onCoverUrlChange={(url) => {
                  setLocalError("");
                  setDraft((prev) => ({ ...prev, cover: { mode: "url", url } }));
                }}
                onCoverFileChange={setCoverFile}
                onClearCover={() => setCoverMode("none")}
              />
            )}
          </div>

          <div className={`moments-composer-options${advancedActive ? " is-dimmed" : ""}`}>
            <MomentVisibilityTrigger
              kind={draft.visibilityKind}
              users={draft.visibilityUsers}
              labelIds={draft.visibilityLabelIds}
              open={openPicker === "visibility"}
              disabled={postState.busy || advancedActive}
              onToggle={() => setOpenPicker((current) => (current === "visibility" ? null : "visibility"))}
            />

            <MomentMentionsTrigger
              mentions={draft.mentions}
              disabledByVisibility={draft.visibilityKind === "only_me"}
              open={openPicker === "mentions"}
              disabled={postState.busy || advancedActive}
              onToggle={() => setOpenPicker((current) => (current === "mentions" ? null : "mentions"))}
            />
          </div>

          {!advancedActive && !postState.busy && openPicker === "visibility" && (
            <MomentVisibilityPanel
              connection={connection}
              accountId={accountId}
              kind={draft.visibilityKind}
              users={draft.visibilityUsers}
              labelIds={draft.visibilityLabelIds}
              labels={labels}
              friends={friends}
              onChangeKind={(visibilityKind) => {
                setLocalError("");
                setDraft((prev) => ({ ...prev, visibilityKind }));
              }}
              onToggleUser={(userId) =>
                setDraft((prev) => ({
                  ...prev,
                  visibilityUsers: prev.visibilityUsers.includes(userId)
                    ? prev.visibilityUsers.filter((id) => id !== userId)
                    : [...prev.visibilityUsers, userId],
                }))
              }
              onToggleLabel={(labelId) =>
                setDraft((prev) => ({
                  ...prev,
                  visibilityLabelIds: prev.visibilityLabelIds.includes(labelId)
                    ? prev.visibilityLabelIds.filter((id) => id !== labelId)
                    : [...prev.visibilityLabelIds, labelId],
                }))
              }
              onClose={() => setOpenPicker(null)}
            />
          )}

          {!advancedActive && !postState.busy && draft.visibilityKind !== "only_me" && openPicker === "mentions" && (
            <MomentMentionsPanel
              connection={connection}
              accountId={accountId}
              mentions={draft.mentions}
              friends={friends}
              onToggleMention={(userId) =>
                setDraft((prev) => ({
                  ...prev,
                  mentions: toggleMention(prev.mentions, userId).next,
                }))
              }
              onClose={() => setOpenPicker(null)}
            />
          )}

          {!advancedActive && draft.visibilityKind !== "only_me" && (
            <MomentMentionChips
              mentions={draft.mentions}
              friends={friends}
              disabled={postState.busy}
              onRemove={(userId) => setDraft((prev) => ({ ...prev, mentions: prev.mentions.filter((id) => id !== userId) }))}
            />
          )}

          <MomentAdvancedDisclosure
            open={draft.advancedOpen}
            value={draft.advancedJson}
            disabled={postState.busy}
            onToggle={() => setDraft((prev) => ({ ...prev, advancedOpen: !prev.advancedOpen }))}
            onChange={(advancedJson) => {
              setLocalError("");
              setDraft((prev) => ({ ...prev, advancedJson }));
            }}
            onClear={() => setDraft((prev) => ({ ...prev, advancedJson: "" }))}
          />

          {errorText && (
            <div className="moments-inline-error" role="alert">
              <AlertCircle size={14} aria-hidden="true" />
              <span>{errorText}</span>
            </div>
          )}

          {confirmDiscard && (
            <div className="moments-discard-bar" role="alertdialog" aria-label={t("moments.discardTitle")}>
              <div className="moments-discard-copy">
                <strong>{t("moments.discardTitle")}</strong>
                <span>{t("moments.discardBody")}</span>
              </div>
              <div className="moments-discard-actions">
                <button type="button" className="moments-btn-secondary" onClick={() => setConfirmDiscard(false)}>
                  {t("moments.keepEditing")}
                </button>
                <button type="button" className="moments-confirm-danger moments-discard-btn" onClick={onClose}>
                  {t("moments.discard")}
                </button>
              </div>
            </div>
          )}
        </div>

        <footer className="moments-composer-footer">
          <div className="moments-composer-progress" role="status" aria-live="polite">
            {postState.busy && (
              <>
                <Loader2 size={14} className="moments-spinner" aria-hidden="true" />
                <span>{statusText}</span>
              </>
            )}
          </div>
          <div className="moments-composer-actions">
            <button type="button" className="moments-btn-secondary" disabled={postState.busy} onClick={requestClose}>
              {t("moments.cancel")}
            </button>
            <button type="submit" className="moments-btn-primary" disabled={!canSubmit}>
              {postState.busy ? statusText : t("moments.composerPost")}
            </button>
          </div>
        </footer>
      </form>
    </dialog>,
    document.body,
  );
}
