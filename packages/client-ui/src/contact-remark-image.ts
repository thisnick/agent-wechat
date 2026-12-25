import { useCallback, useEffect, useRef, useState } from "react";
import { NativeApiError, type NativeWeChatClient } from "@agent-wechat/shared";
import type { BrowserCache, SavedBlob } from "./browser-cache.ts";
import type { Connection } from "./connection.ts";
import { MAX_CONTACT_REMARK_IMAGE_BYTES } from "./contact-privacy.ts";
import { t } from "./i18n.ts";
import { readableError } from "./readable-error.ts";

const ALLOWED_IMAGE_MIME_TYPES = new Set(["image/jpeg", "image/png", "image/webp", "image/gif"]);
const REMARK_IMAGE_SAVED_FLASH_MS = 2_000;

export type ContactRemarkImageFetcher = Pick<NativeWeChatClient, "contactRemarkImage">;
export type ContactRemarkImagePersistentStore = Pick<BrowserCache, "blob" | "saveBlob" | "deleteBlob">;

export type ContactRemarkImageUrlOps = {
  createObjectURL: (blob: Blob) => string;
  revokeObjectURL: (url: string) => void;
};

export type RemarkImageLoadResult = { kind: "loaded"; url: string } | { kind: "not_set" } | { kind: "forbidden" } | { kind: "error"; message: string };

type CachedEntry = {
  revision: string;
  url: string;
  contentType: string;
};

type PendingLoad = {
  revision: string;
  controller: AbortController;
  promise: Promise<RemarkImageLoadResult>;
};

const cacheKey = (account: string, contactId: string) => JSON.stringify([account, contactId]);
const blobKey = (contactId: string) => `remark-image:${contactId}`;

/**
 * Per-connection cache for contacts' private remark images, keyed by account,
 * contact ID, and `remarkImageRevision`, backed by IndexedDB across reloads.
 */
export class ContactRemarkImageCache {
  private readonly client: ContactRemarkImageFetcher;
  private readonly persistent?: ContactRemarkImagePersistentStore;
  private readonly now: () => number;
  private readonly urlOps: ContactRemarkImageUrlOps;
  private readonly entries = new Map<string, CachedEntry>();
  private readonly pending = new Map<string, PendingLoad>();
  private readonly generations = new Map<string, number>();
  private globalGeneration = 0;
  private closed = false;

  constructor(
    client: ContactRemarkImageFetcher,
    options: {
      persistent?: ContactRemarkImagePersistentStore;
      now?: () => number;
      urlOps?: ContactRemarkImageUrlOps;
    } = {},
  ) {
    this.client = client;
    this.persistent = options.persistent;
    this.now = options.now ?? Date.now;
    this.urlOps = options.urlOps ?? {
      createObjectURL: (blob) => URL.createObjectURL(blob),
      revokeObjectURL: (url) => URL.revokeObjectURL(url),
    };
  }

  private generation(key: string): string {
    return `${this.globalGeneration}:${this.generations.get(key) ?? 0}`;
  }

  private bump(key?: string): void {
    if (key === undefined) {
      this.globalGeneration += 1;
      return;
    }
    this.generations.set(key, (this.generations.get(key) ?? 0) + 1);
  }

  peek(account: string, contactId: string, revision: string): string | null {
    const entry = this.entries.get(cacheKey(account, contactId));
    if (!entry || entry.revision !== revision) return null;
    return entry.url;
  }

  load(account: string, contactId: string, revision: string, options: { force?: boolean } = {}): Promise<RemarkImageLoadResult> {
    if (this.closed) return Promise.resolve({ kind: "not_set" });
    const key = cacheKey(account, contactId);
    const force = options.force === true;

    if (!force) {
      const inFlight = this.pending.get(key);
      if (inFlight && inFlight.revision === revision) return inFlight.promise;
      const cached = this.entries.get(key);
      if (cached && cached.revision === revision) return Promise.resolve({ kind: "loaded", url: cached.url });
    }

    const previous = this.pending.get(key);
    if (previous) {
      previous.controller.abort();
      this.pending.delete(key);
    }

    const controller = new AbortController();
    const expectedGen = this.generation(key);
    const record: PendingLoad = {
      revision,
      controller,
      promise: Promise.resolve({ kind: "not_set" }),
    };

    const run = async (): Promise<RemarkImageLoadResult> => {
      try {
        if (!force && this.persistent) {
          let saved: SavedBlob | undefined;
          try {
            saved = await this.persistent.blob("media", account, blobKey(contactId));
          } catch {
            saved = undefined;
          }
          if (this.closed || controller.signal.aborted || this.generation(key) !== expectedGen) {
            return { kind: "not_set" };
          }
          if (saved && saved.etag === revision && saved.blob.size > 0) {
            return { kind: "loaded", url: this.commit(key, revision, saved.blob, saved.blob.type || "image/jpeg") };
          }
        }

        const reply = await this.client.contactRemarkImage(account, contactId, controller.signal);
        if (this.closed || controller.signal.aborted || this.generation(key) !== expectedGen) {
          return { kind: "not_set" };
        }
        const blob = new Blob([new Uint8Array(reply.bytes)], { type: reply.contentType });
        const url = this.commit(key, revision, blob, reply.contentType);
        if (this.persistent) {
          this.persistent.saveBlob("media", account, blobKey(contactId), {
            blob,
            checkedAt: this.now(),
            etag: revision,
          });
        }
        return { kind: "loaded", url };
      } catch (error) {
        if (controller.signal.aborted || this.closed || this.generation(key) !== expectedGen) {
          return { kind: "not_set" };
        }
        if (error instanceof NativeApiError) {
          if (error.code === "contact_remark_image_not_set" || error.status === 404) return { kind: "not_set" };
          if (error.status === 403 || error.status === 401) return { kind: "forbidden" };
        }
        return { kind: "error", message: readableError(error) };
      } finally {
        if (this.pending.get(key) === record) this.pending.delete(key);
      }
    };

    record.promise = run();
    this.pending.set(key, record);
    return record.promise;
  }

  private commit(key: string, revision: string, blob: Blob, contentType: string): string {
    const nextUrl = this.urlOps.createObjectURL(blob);
    const previous = this.entries.get(key);
    this.entries.set(key, { revision, url: nextUrl, contentType });
    if (previous && previous.url !== nextUrl) this.urlOps.revokeObjectURL(previous.url);
    return nextUrl;
  }

  remove(account: string, contactId: string): void {
    const key = cacheKey(account, contactId);
    this.bump(key);
    const inFlight = this.pending.get(key);
    if (inFlight) {
      inFlight.controller.abort();
      this.pending.delete(key);
    }
    const existing = this.entries.get(key);
    if (existing) {
      this.entries.delete(key);
      this.urlOps.revokeObjectURL(existing.url);
    }
    this.persistent?.deleteBlob("media", account, blobKey(contactId));
  }

  clear(account?: string): void {
    if (account !== undefined) {
      for (const [key, inFlight] of [...this.pending]) {
        if ((JSON.parse(key) as string[])[0] === account) {
          this.bump(key);
          inFlight.controller.abort();
          this.pending.delete(key);
        }
      }
      for (const [key, entry] of [...this.entries]) {
        if ((JSON.parse(key) as string[])[0] === account) {
          this.bump(key);
          this.entries.delete(key);
          this.urlOps.revokeObjectURL(entry.url);
        }
      }
      return;
    }
    this.bump();
    for (const inFlight of this.pending.values()) inFlight.controller.abort();
    this.pending.clear();
    for (const entry of this.entries.values()) this.urlOps.revokeObjectURL(entry.url);
    this.entries.clear();
  }

  close(): void {
    this.closed = true;
    this.clear();
  }
}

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

export type RemarkImagePhase = "idle" | "uploading" | "removing" | "updating" | "saved" | "removed" | "failed" | "uncertain";

/**
 * Loads, uploads, replaces, and removes an ordinary contact's private remark image,
 * using `ContactRemarkImageCache` for revision-keyed caching and never silently retrying
 * uncertain writes.
 */
export function useContactRemarkImage({
  connection,
  account,
  contactId,
  revision,
  remarkPending,
  dataReads,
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
  enabled: boolean;
  refreshContact: () => void;
  changed: () => void;
}) {
  const [url, setUrl] = useState<string | null>(() =>
    enabled && contactId && revision ? connection.contactRemarkImages.peek(account, contactId, revision) : null,
  );
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [loadPermissionDenied, setLoadPermissionDenied] = useState(false);
  const [notSetConfirmed, setNotSetConfirmed] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);

  const [phase, setPhase] = useState<RemarkImagePhase>("idle");
  const [actionError, setActionError] = useState("");
  const [actionPermissionDenied, setActionPermissionDenied] = useState(false);
  const [pendingChange, setPendingChange] = useState<{ kind: "set" | "remove"; previousRevision: string | null; afterReads: number } | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const mountedRef = useRef(true);
  const scopeKey = `${account}\0${contactId ?? ""}\0${enabled}`;
  const scopeRef = useRef(scopeKey);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
    };
  }, []);

  // Reset per-contact state when switching contact or account.
  useEffect(() => {
    if (scopeRef.current === scopeKey) return;
    scopeRef.current = scopeKey;
    abortRef.current?.abort();
    abortRef.current = null;
    setPhase("idle");
    setActionError("");
    setActionPermissionDenied(false);
    setPendingChange(null);
    setLoadError("");
    setLoadPermissionDenied(false);
    setNotSetConfirmed(false);
    setLoadAttempt(0);
  }, [scopeKey]);

  // Load cached/remote image whenever revision is present.
  useEffect(() => {
    if (!enabled || !contactId || !revision) {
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
      if (cancelled || !mountedRef.current) return;
      setLoading(false);
      if (result.kind === "loaded") {
        setUrl(result.url);
      } else if (result.kind === "not_set") {
        setUrl(null);
        setNotSetConfirmed(true);
      } else if (result.kind === "forbidden") {
        setUrl(null);
        setLoadPermissionDenied(true);
      } else {
        setUrl(null);
        setLoadError(result.message);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [account, contactId, revision, enabled, loadAttempt, connection]);

  // Settle post-upload / post-remove pending state once remarkPending clears after a fresh read.
  useEffect(() => {
    if (!pendingChange) return;
    const freshRead = dataReads > pendingChange.afterReads;
    const settled =
      !remarkPending && (pendingChange.kind === "remove" ? revision === null : revision !== null && (revision !== pendingChange.previousRevision || freshRead));
    if (!settled) return;
    setPendingChange(null);
    setPhase(pendingChange.kind === "remove" ? "removed" : "saved");
    if (pendingChange.kind === "set" && revision === pendingChange.previousRevision) {
      setLoadAttempt((n) => n + 1);
    }
  }, [pendingChange, remarkPending, revision, dataReads]);

  // Auto-fade transient saved/removed status.
  useEffect(() => {
    if (phase !== "saved" && phase !== "removed") return;
    const timer = setTimeout(() => setPhase("idle"), REMARK_IMAGE_SAVED_FLASH_MS);
    return () => clearTimeout(timer);
  }, [phase]);

  const busy = phase === "uploading" || phase === "removing";

  const upload = useCallback(
    async (file: File) => {
      if (!enabled || !contactId || busy) return;
      const validationError = validateRemarkImageFile(file);
      if (validationError) {
        setActionError(validationError);
        setPhase("failed");
        return;
      }
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      const previousRevision = revision;
      setActionError("");
      setPhase("uploading");
      try {
        const updated = await connection.session.client.setContactRemarkImage(account, contactId, file, file.type || "image/jpeg", controller.signal);
        if (controller.signal.aborted || !mountedRef.current) return;
        connection.contactRemarkImages.remove(account, contactId);
        refreshContact();
        changed();
        if (updated.remarkPending || updated.remarkImageRevision === null) {
          setPendingChange({ kind: "set", previousRevision, afterReads: dataReads });
          setPhase("updating");
        } else {
          setPendingChange(null);
          setPhase("saved");
          if (updated.remarkImageRevision === previousRevision) setLoadAttempt((n) => n + 1);
        }
      } catch (error) {
        if (controller.signal.aborted || !mountedRef.current) return;
        const classified = classifyRemarkImageWriteError(error);
        setActionError(classified.message);
        if (classified.permissionDenied) setActionPermissionDenied(true);
        setPhase(classified.uncertain ? "uncertain" : "failed");
        refreshContact();
      } finally {
        if (abortRef.current === controller) abortRef.current = null;
      }
    },
    [account, busy, changed, connection, contactId, dataReads, enabled, refreshContact, revision],
  );

  const remove = useCallback(async () => {
    if (!enabled || !contactId || busy) return;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    const previousRevision = revision;
    setActionError("");
    setPhase("removing");
    try {
      const updated = await connection.session.client.removeContactRemarkImage(account, contactId, controller.signal);
      if (controller.signal.aborted || !mountedRef.current) return;
      connection.contactRemarkImages.remove(account, contactId);
      setUrl(null);
      refreshContact();
      changed();
      if (updated.remarkPending || updated.remarkImageRevision !== null) {
        setPendingChange({ kind: "remove", previousRevision, afterReads: dataReads });
        setPhase("updating");
      } else {
        setPendingChange(null);
        setPhase("removed");
      }
    } catch (error) {
      if (controller.signal.aborted || !mountedRef.current) return;
      const classified = classifyRemarkImageWriteError(error);
      setActionError(classified.message);
      if (classified.permissionDenied) setActionPermissionDenied(true);
      setPhase(classified.uncertain ? "uncertain" : "failed");
      refreshContact();
    } finally {
      if (abortRef.current === controller) abortRef.current = null;
    }
  }, [account, busy, changed, connection, contactId, dataReads, enabled, refreshContact, revision]);

  const checkStatus = useCallback(() => {
    setActionError("");
    setPhase("idle");
    setPendingChange(null);
    refreshContact();
    setLoadAttempt((n) => n + 1);
  }, [refreshContact]);

  const retryLoad = useCallback(() => {
    setLoadAttempt((n) => n + 1);
  }, []);

  const hasImage = enabled && revision !== null && !notSetConfirmed;

  return {
    url,
    hasImage,
    loading,
    loadError,
    loadPermissionDenied,
    phase,
    busy,
    updating: phase === "updating",
    actionError,
    actionPermissionDenied,
    upload,
    remove,
    retryLoad,
    checkStatus,
  };
}
