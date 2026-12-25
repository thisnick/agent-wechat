import { useCallback, useEffect, useRef, useState } from "react";
import { NativeApiError } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { MAX_CONTACT_REMARK_IMAGE_BYTES } from "./contact-privacy.ts";
import { t } from "./i18n.ts";
import { readableError } from "./readable-error.ts";

export {
  ContactRemarkImageCache,
  type ContactRemarkImageFetcher,
  type ContactRemarkImagePersistentStore,
  type ContactRemarkImageUrlOps,
  type RemarkImageInvalidation,
  type RemarkImageLoadResult,
} from "./contact-remark-image-cache.ts";

const ALLOWED_IMAGE_MIME_TYPES = new Set(["image/jpeg", "image/png", "image/webp", "image/gif"]);
const REMARK_IMAGE_SAVED_FLASH_MS = 2_000;
const REMARK_IMAGE_POLL_MS = 2_500;
const REMARK_IMAGE_POLL_LIMIT = 6;

/** Validate a user-selected file before uploading it as a contact's remark image. */
export function validateRemarkImageFile(file: { size: number; type: string }): string | null {
  if (file.size <= 0 || file.size > MAX_CONTACT_REMARK_IMAGE_BYTES) {
    return t("contactsUi.remarkImageFormatError");
  }
  const mime = file.type.trim().toLowerCase();
  if (mime && !ALLOWED_IMAGE_MIME_TYPES.has(mime)) {
    return t("contactsUi.remarkImageFormatError");
  }
  return null;
}

/** Classify a remark-image write failure into user-facing copy, permission, and uncertainty flags. */
export function classifyRemarkImageWriteError(error: unknown): {
  message: string;
  permissionDenied: boolean;
  uncertain: boolean;
} {
  if (error instanceof NativeApiError) {
    if (error.status === 403) {
      return { message: t("contactsUi.remarkImagePermission"), permissionDenied: true, uncertain: false };
    }
    if (error.code === "image_size_limit" || error.code === "invalid_contact_remark_image") {
      return { message: t("contactsUi.remarkImageFormatError"), permissionDenied: false, uncertain: false };
    }
    if (error.code === "ordinary_contact_required") {
      return { message: t("contactsUi.remarkImageOrdinaryOnly"), permissionDenied: false, uncertain: false };
    }
    if (error.status >= 400 && error.status < 500 && ![408, 429].includes(error.status)) {
      return { message: readableError(error), permissionDenied: false, uncertain: false };
    }
  }
  return {
    message: t("contactsUi.remarkImageUncertain"),
    permissionDenied: false,
    uncertain: true,
  };
}

export type RemarkImagePhase = "idle" | "uploading" | "removing" | "updating" | "unsynced" | "saved" | "removed" | "failed" | "uncertain";

type PendingImageChange = {
  kind: "set" | "remove";
  previousRevision: string | null;
  afterReads: number;
};

/** Loads and tracks the cached object URL for one contact's remark image, dropping revoked URLs on cache invalidation. */
function useRemarkImageLoader({
  connection,
  account,
  contactId,
  revision,
  enabled,
  suspended,
}: {
  connection: Connection;
  account: string;
  contactId: string | null;
  revision: string | null;
  enabled: boolean;
  suspended: boolean;
}) {
  const [url, setUrl] = useState<string | null>(() =>
    enabled && contactId && revision && !suspended ? connection.contactRemarkImages.peek(account, contactId, revision) : null,
  );
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [loadPermissionDenied, setLoadPermissionDenied] = useState(false);
  const [notSetConfirmed, setNotSetConfirmed] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);

  const scopeKey = `${account}\0${contactId ?? ""}\0${enabled}`;
  const scopeRef = useRef(scopeKey);
  const suspendedRef = useRef(suspended);
  suspendedRef.current = suspended;

  useEffect(() => {
    if (scopeRef.current === scopeKey) return;
    scopeRef.current = scopeKey;
    setUrl(null);
    setLoading(false);
    setLoadError("");
    setLoadPermissionDenied(false);
    setNotSetConfirmed(false);
    setLoadAttempt(0);
  }, [scopeKey]);

  // Drop revoked URLs whenever the cache invalidates this contact or account.
  useEffect(() => {
    if (!enabled || !contactId) return;
    return connection.contactRemarkImages.subscribe((event) => {
      if (event.account && event.account !== account) return;
      if (event.contactId && event.contactId !== contactId) return;
      setUrl(null);
      if (!suspendedRef.current) setLoadAttempt((n) => n + 1);
    });
  }, [account, connection, contactId, enabled]);

  useEffect(() => {
    if (!enabled || !contactId || !revision || suspended) {
      setUrl(null);
      setLoading(false);
      setLoadError("");
      setLoadPermissionDenied(false);
      setNotSetConfirmed(false);
      return;
    }
    const cached = loadAttempt === 0 ? connection.contactRemarkImages.peek(account, contactId, revision) : null;
    if (cached) {
      setUrl(cached);
      setLoading(false);
      setLoadError("");
      setLoadPermissionDenied(false);
      setNotSetConfirmed(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setLoadError("");
    setLoadPermissionDenied(false);
    setNotSetConfirmed(false);
    void connection.contactRemarkImages.load(account, contactId, revision, { force: loadAttempt > 0 }).then((result) => {
      if (cancelled) return;
      setLoading(false);
      if (result.kind === "loaded") {
        setUrl(result.url);
      } else if (result.kind === "not_set") {
        setUrl(null);
        setNotSetConfirmed(true);
      } else if (result.kind === "forbidden") {
        setUrl(null);
        setLoadPermissionDenied(true);
      } else if (result.kind === "aborted") {
        setUrl(null);
      } else {
        setUrl(null);
        setLoadError(result.message);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [account, connection, contactId, enabled, loadAttempt, revision, suspended]);

  const reload = useCallback(() => {
    setLoadAttempt((n) => n + 1);
  }, []);

  const clearUrl = useCallback(() => {
    setUrl(null);
  }, []);

  return { url, loading, loadError, loadPermissionDenied, notSetConfirmed, reload, clearUrl };
}

/**
 * Loads, uploads, replaces, and removes an ordinary contact's private remark image,
 * using `ContactRemarkImageCache` for revision-keyed caching, polling boundedly while
 * background sync completes, and never silently retrying uncertain writes.
 */
export function useContactRemarkImage({
  connection,
  account,
  contactId,
  revision,
  remarkPending,
  dataReads,
  getDataReads,
  enabled,
  refreshContact,
  changed,
}: {
  connection: Connection;
  account: string;
  contactId: string | null;
  revision: string | null;
  remarkPending: boolean;
  dataReads: number;
  getDataReads: () => number;
  enabled: boolean;
  refreshContact: () => void;
  changed: () => void;
}) {
  const [phase, setPhase] = useState<RemarkImagePhase>("idle");
  const [actionError, setActionError] = useState("");
  const [actionPermissionDenied, setActionPermissionDenied] = useState(false);
  const [pendingChange, setPendingChange] = useState<PendingImageChange | null>(null);
  const [pollCount, setPollCount] = useState(0);

  const mountedRef = useRef(true);
  const scopeKey = `${account}\0${contactId ?? ""}\0${enabled}`;
  const scopeRef = useRef(scopeKey);
  const refreshRef = useRef(refreshContact);
  refreshRef.current = refreshContact;
  const getDataReadsRef = useRef(getDataReads);
  getDataReadsRef.current = getDataReads;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (scopeRef.current === scopeKey) return;
    scopeRef.current = scopeKey;
    setPhase("idle");
    setActionError("");
    setActionPermissionDenied(false);
    setPendingChange(null);
    setPollCount(0);
  }, [scopeKey]);

  const busy = phase === "uploading" || phase === "removing";
  const updating = phase === "updating";

  const loader = useRemarkImageLoader({
    connection,
    account,
    contactId,
    revision,
    enabled,
    suspended: busy || updating,
  });

  // Settle post-upload / post-remove pending state once remarkPending clears after a fresh read.
  useEffect(() => {
    if (!pendingChange) return;
    const freshRead = dataReads > pendingChange.afterReads;
    const settled =
      !remarkPending && (pendingChange.kind === "remove" ? revision === null : revision !== null && (revision !== pendingChange.previousRevision || freshRead));
    if (!settled) return;
    setPendingChange(null);
    setPollCount(0);
    setPhase(pendingChange.kind === "remove" ? "removed" : "saved");
    if (pendingChange.kind === "set") loader.reload();
  }, [pendingChange, remarkPending, revision, dataReads, loader.reload]);

  // Bounded polling while waiting for background contact refresh after PUT/DELETE.
  useEffect(() => {
    if (!pendingChange || phase !== "updating") return;
    if (pollCount >= REMARK_IMAGE_POLL_LIMIT) {
      setPhase("unsynced");
      return;
    }
    const timer = setTimeout(() => {
      setPollCount((count) => count + 1);
      refreshRef.current();
    }, REMARK_IMAGE_POLL_MS);
    return () => clearTimeout(timer);
  }, [pendingChange, phase, pollCount]);

  // Auto-fade transient saved/removed status.
  useEffect(() => {
    if (phase !== "saved" && phase !== "removed") return;
    const timer = setTimeout(() => setPhase("idle"), REMARK_IMAGE_SAVED_FLASH_MS);
    return () => clearTimeout(timer);
  }, [phase]);

  const runMutation = useCallback(
    async (kind: "set" | "remove", file?: File) => {
      if (!enabled || !contactId || busy || updating) return;
      if (kind === "set" && file) {
        const validationError = validateRemarkImageFile(file);
        if (validationError) {
          setActionError(validationError);
          setPhase((current) => (current === "saved" || current === "removed" ? "idle" : current));
          return;
        }
      }
      const callScope = scopeRef.current;
      const previousRevision = revision;
      setActionError("");
      setPendingChange(null);
      setPollCount(0);
      setPhase(kind === "set" ? "uploading" : "removing");
      try {
        // Do not abort on unmount: accepted daemon writes must still invalidate caches and refresh.
        const updated =
          kind === "set" && file
            ? await connection.session.client.setContactRemarkImage(account, contactId, file, file.type || "image/jpeg")
            : await connection.session.client.removeContactRemarkImage(account, contactId);
        connection.contactRemarkImages.remove(account, contactId);
        refreshRef.current();
        changed();
        if (!mountedRef.current || scopeRef.current !== callScope) return;
        loader.clearUrl();
        const stillPending =
          kind === "set" ? updated.remarkPending || updated.remarkImageRevision === null : updated.remarkPending || updated.remarkImageRevision !== null;
        if (stillPending) {
          setPendingChange({ kind, previousRevision, afterReads: getDataReadsRef.current() });
          setPhase("updating");
        } else {
          setPhase(kind === "set" ? "saved" : "removed");
          if (kind === "set") loader.reload();
        }
      } catch (error) {
        refreshRef.current();
        if (!mountedRef.current || scopeRef.current !== callScope) return;
        const classified = classifyRemarkImageWriteError(error);
        setActionError(classified.message);
        if (classified.permissionDenied) setActionPermissionDenied(true);
        setPhase(classified.uncertain ? "uncertain" : "failed");
      }
    },
    [account, busy, changed, connection, contactId, enabled, loader.clearUrl, loader.reload, revision, updating],
  );

  const upload = useCallback((file: File) => runMutation("set", file), [runMutation]);
  const remove = useCallback(() => runMutation("remove"), [runMutation]);

  const checkStatus = useCallback(() => {
    setActionError("");
    setPollCount(0);
    if (pendingChange) {
      setPhase("updating");
    } else {
      setPhase("idle");
    }
    refreshRef.current();
    loader.reload();
  }, [loader.reload, pendingChange]);

  const hasImage = enabled && revision !== null && !loader.notSetConfirmed;

  return {
    url: loader.url,
    hasImage,
    loading: loader.loading,
    loadError: loader.loadError,
    loadPermissionDenied: loader.loadPermissionDenied,
    phase,
    busy,
    updating,
    actionError,
    actionPermissionDenied,
    upload,
    remove,
    retryLoad: loader.reload,
    checkStatus,
  };
}
