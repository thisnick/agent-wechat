import type { OwnProfilePatchInput, OwnProfileView } from "@agent-wechat/shared";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { readableProfileError } from "./profile-helpers.ts";

type ProfileListener = (accountId: string, profile: OwnProfileView) => void;
const listeners = new Set<ProfileListener>();

function broadcastOwnProfile(accountId: string, profile: OwnProfileView, source?: ProfileListener | null): void {
  for (const listener of listeners) {
    if (listener !== source) listener(accountId, profile);
  }
}

export type OwnProfileHandle = {
  profile: OwnProfileView | null;
  coverUrl: string | null;
  loading: boolean;
  refreshing: boolean;
  saving: boolean;
  error: string;
  refresh: () => Promise<void>;
  updateProfile: (patch: OwnProfilePatchInput) => Promise<OwnProfileView>;
  uploadAvatar: (bytes: Uint8Array, contentType?: string) => Promise<OwnProfileView>;
  uploadCover: (bytes: Uint8Array, options?: { contentType?: string; offset?: number }) => Promise<OwnProfileView>;
};

/**
 * Shared own-profile state hook used by both Me Hub and the My Moments self album.
 * Loads personal profile metadata, manages the live Moments cover object URL,
 * and propagates avatar/profile updates across views and the AvatarCache.
 */
export function useOwnProfile(connection: Connection, accountId: string | null, ownUsername?: string | null): OwnProfileHandle {
  const [profile, setProfile] = useState<OwnProfileView | null>(null);
  const [coverUrl, setCoverUrl] = useState<string | null>(null);
  const [loading, setLoading] = useState(Boolean(accountId));
  const [refreshing, setRefreshing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const mountedRef = useRef(true);
  const activeAccountRef = useRef<string | null>(accountId);
  activeAccountRef.current = accountId;
  const coverUrlRef = useRef<string | null>(null);
  const coverRevRef = useRef<string | null>(null);
  const coverAbortRef = useRef<AbortController | null>(null);
  const profileAbortRef = useRef<AbortController | null>(null);
  const requestIdRef = useRef(0);
  const refreshingRef = useRef(false);
  const profileRef = useRef<OwnProfileView | null>(null);
  profileRef.current = profile;
  const selfListenerRef = useRef<ProfileListener | null>(null);
  const ownUsernameRef = useRef<string | null>(null);
  ownUsernameRef.current = ownUsername || profile?.username || null;

  const revokeCover = useCallback(() => {
    if (coverUrlRef.current) {
      URL.revokeObjectURL(coverUrlRef.current);
      coverUrlRef.current = null;
    }
    coverRevRef.current = null;
    if (mountedRef.current) setCoverUrl(null);
  }, []);

  const loadCover = useCallback(
    async (targetAccount: string, nextProfile: OwnProfileView) => {
      if (!mountedRef.current || activeAccountRef.current !== targetAccount) return;
      if (!nextProfile.cover.available) {
        coverAbortRef.current?.abort();
        revokeCover();
        return;
      }
      const rev = nextProfile.cover.revision ?? "present";
      if (coverRevRef.current === rev && coverUrlRef.current) return;
      coverAbortRef.current?.abort();
      const controller = new AbortController();
      coverAbortRef.current = controller;
      try {
        const reply = await connection.session.client.ownCover(targetAccount, controller.signal);
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== targetAccount) return;
        const nextUrl = URL.createObjectURL(new Blob([new Uint8Array(reply.bytes)], { type: reply.contentType }));
        if (coverUrlRef.current) URL.revokeObjectURL(coverUrlRef.current);
        coverUrlRef.current = nextUrl;
        coverRevRef.current = rev;
        setCoverUrl(nextUrl);
      } catch {
        // Cover is decorative; keep the gradient fallback when unavailable or aborted.
      }
    },
    [connection.session.client, revokeCover],
  );

  const loadProfile = useCallback(
    async (forceRefresh: boolean) => {
      const targetAccount = activeAccountRef.current;
      if (!targetAccount) return;
      profileAbortRef.current?.abort();
      const controller = new AbortController();
      profileAbortRef.current = controller;
      const reqId = ++requestIdRef.current;
      if (forceRefresh) {
        refreshingRef.current = true;
        setRefreshing(true);
      } else {
        setLoading((prev) => prev || profile === null);
      }
      setError("");
      try {
        const next = await connection.session.client.ownProfile(targetAccount, {
          refresh: forceRefresh,
          signal: controller.signal,
        });
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== targetAccount || reqId !== requestIdRef.current) return;
        setProfile(next);
        broadcastOwnProfile(targetAccount, next, selfListenerRef.current);
        void loadCover(targetAccount, next);
      } catch (cause) {
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== targetAccount || reqId !== requestIdRef.current) return;
        setError(readableProfileError(cause));
      } finally {
        if (mountedRef.current && activeAccountRef.current === targetAccount && reqId === requestIdRef.current) {
          refreshingRef.current = false;
          setLoading(false);
          setRefreshing(false);
        }
      }
    },
    [connection.session.client, loadCover, profile],
  );

  useEffect(() => {
    mountedRef.current = true;
    profileAbortRef.current?.abort();
    coverAbortRef.current?.abort();
    refreshingRef.current = false;
    setRefreshing(false);
    revokeCover();
    setProfile(null);
    setError("");
    if (!accountId) {
      setLoading(false);
      return;
    }
    setLoading(true);
    const controller = new AbortController();
    profileAbortRef.current = controller;
    const reqId = ++requestIdRef.current;
    void connection.session.client
      .ownProfile(accountId, { signal: controller.signal })
      .then((next) => {
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== accountId || reqId !== requestIdRef.current) return;
        setProfile(next);
        void loadCover(accountId, next);
      })
      .catch((cause) => {
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== accountId || reqId !== requestIdRef.current) return;
        setError(readableProfileError(cause));
      })
      .finally(() => {
        if (!controller.signal.aborted && mountedRef.current && activeAccountRef.current === accountId && reqId === requestIdRef.current) {
          setLoading(false);
        }
      });
    return () => {
      controller.abort();
      coverAbortRef.current?.abort();
    };
  }, [accountId, connection.session.client, loadCover, revokeCover]);

  useEffect(() => {
    const onExternalUpdate: ProfileListener = (changedAccount, next) => {
      if (!mountedRef.current || !accountId || changedAccount !== accountId) return;
      setProfile(next);
      void loadCover(accountId, next);
    };
    selfListenerRef.current = onExternalUpdate;
    listeners.add(onExternalUpdate);
    return () => {
      listeners.delete(onExternalUpdate);
      if (selfListenerRef.current === onExternalUpdate) selfListenerRef.current = null;
    };
  }, [accountId, loadCover]);

  useEffect(() => {
    if (!accountId) return;
    const reloadFromLocal = () => {
      if (!mountedRef.current || activeAccountRef.current !== accountId || refreshingRef.current) return;
      profileAbortRef.current?.abort();
      const controller = new AbortController();
      profileAbortRef.current = controller;
      const reqId = ++requestIdRef.current;
      void connection.session.client
        .ownProfile(accountId, { signal: controller.signal })
        .then((next) => {
          if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== accountId || reqId !== requestIdRef.current) return;
          setError("");
          setProfile(next);
          broadcastOwnProfile(accountId, next, selfListenerRef.current);
          void loadCover(accountId, next);
        })
        .catch((cause) => {
          if (
            !controller.signal.aborted &&
            mountedRef.current &&
            activeAccountRef.current === accountId &&
            reqId === requestIdRef.current &&
            profileRef.current === null
          ) {
            setError(readableProfileError(cause));
          }
        })
        .finally(() => {
          if (mountedRef.current && activeAccountRef.current === accountId && reqId === requestIdRef.current) {
            refreshingRef.current = false;
            setLoading(false);
            setRefreshing(false);
          }
        });
    };
    const offEvent = connection.session.onEvent((event, eventAccount) => {
      if (eventAccount !== accountId) return;
      if (event.kind !== "contact.updated" || event.data.source !== "remote_sync") return;
      const targetOwn = ownUsernameRef.current;
      if (targetOwn && event.data.contactId === targetOwn) reloadFromLocal();
    });
    const offGap = connection.session.onEventGap((gapAccount) => {
      if (gapAccount === accountId) reloadFromLocal();
    });
    return () => {
      offEvent();
      offGap();
    };
  }, [accountId, connection.session, loadCover]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      profileAbortRef.current?.abort();
      coverAbortRef.current?.abort();
      if (coverUrlRef.current) {
        URL.revokeObjectURL(coverUrlRef.current);
        coverUrlRef.current = null;
      }
    };
  }, []);

  const refresh = useCallback(async () => {
    await loadProfile(true);
  }, [loadProfile]);

  const updateProfile = useCallback(
    async (patch: OwnProfilePatchInput): Promise<OwnProfileView> => {
      if (!accountId) throw new Error("No active account");
      const targetAccount = accountId;
      setSaving(true);
      setError("");
      try {
        const updated = await connection.session.client.updateOwnProfile(targetAccount, patch);
        if (mountedRef.current && activeAccountRef.current === targetAccount) setProfile(updated);
        broadcastOwnProfile(targetAccount, updated, selfListenerRef.current);
        void connection.session.refresh().catch(() => {});
        return updated;
      } catch (cause) {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setError(readableProfileError(cause));
        throw cause;
      } finally {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setSaving(false);
      }
    },
    [accountId, connection.session],
  );

  const uploadAvatar = useCallback(
    async (bytes: Uint8Array, contentType = "image/jpeg"): Promise<OwnProfileView> => {
      if (!accountId) throw new Error("No active account");
      const targetAccount = accountId;
      setSaving(true);
      setError("");
      try {
        const updated = await connection.session.client.updateOwnAvatar(targetAccount, bytes, contentType);
        if (mountedRef.current && activeAccountRef.current === targetAccount) setProfile(updated);
        broadcastOwnProfile(targetAccount, updated, selfListenerRef.current);
        const username = updated.username || ownUsername;
        if (username) {
          await connection.avatars.load(targetAccount, username, true).catch(() => {});
        }
        void connection.session.refresh().catch(() => {});
        return updated;
      } catch (cause) {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setError(readableProfileError(cause));
        throw cause;
      } finally {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setSaving(false);
      }
    },
    [accountId, connection.avatars, connection.session, ownUsername],
  );

  const uploadCover = useCallback(
    async (bytes: Uint8Array, options: { contentType?: string; offset?: number } = {}): Promise<OwnProfileView> => {
      if (!accountId) throw new Error("No active account");
      const targetAccount = accountId;
      setSaving(true);
      setError("");
      try {
        const updated = await connection.session.client.updateOwnCover(targetAccount, bytes, options);
        if (mountedRef.current && activeAccountRef.current === targetAccount) setProfile(updated);
        coverRevRef.current = null;
        broadcastOwnProfile(targetAccount, updated, selfListenerRef.current);
        await loadCover(targetAccount, updated);
        return updated;
      } catch (cause) {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setError(readableProfileError(cause));
        throw cause;
      } finally {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setSaving(false);
      }
    },
    [accountId, connection.session.client, loadCover],
  );

  return {
    profile,
    coverUrl,
    loading,
    refreshing,
    saving,
    error,
    refresh,
    updateProfile,
    uploadAvatar,
    uploadCover,
  };
}
