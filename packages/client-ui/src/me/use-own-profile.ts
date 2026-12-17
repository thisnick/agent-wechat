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
 * Loads personal profile metadata, serves the Moments cover through `connection.ownCover`
 * (cached in memory and `BrowserCache` IndexedDB across views and reloads), and
 * propagates avatar/profile updates across views and `AvatarCache`.
 */
export function useOwnProfile(connection: Connection, accountId: string | null, ownUsername?: string | null): OwnProfileHandle {
  const ownCover = connection.ownCover;
  const [profile, setProfile] = useState<OwnProfileView | null>(() => (accountId ? ownCover.peekProfile(accountId) : null));
  const [coverUrl, setCoverUrl] = useState<string | null>(() => (accountId ? ownCover.peek(accountId) : null));
  const [loading, setLoading] = useState(() => Boolean(accountId && !ownCover.peekProfile(accountId)));
  const [refreshing, setRefreshing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const mountedRef = useRef(true);
  const activeAccountRef = useRef<string | null>(accountId);
  activeAccountRef.current = accountId;
  const profileAbortRef = useRef<AbortController | null>(null);
  const requestIdRef = useRef(0);
  const refreshingRef = useRef(false);
  const profileRef = useRef<OwnProfileView | null>(null);
  profileRef.current = profile;
  const selfListenerRef = useRef<ProfileListener | null>(null);
  const ownUsernameRef = useRef<string | null>(null);
  ownUsernameRef.current = ownUsername || profile?.username || null;

  const syncCover = useCallback(
    async (targetAccount: string, nextProfile: OwnProfileView) => {
      if (!mountedRef.current || activeAccountRef.current !== targetAccount) return;
      if (!nextProfile.cover.available) {
        ownCover.remove(targetAccount);
        if (mountedRef.current && activeAccountRef.current === targetAccount) setCoverUrl(null);
        return;
      }
      const url = await ownCover.load(targetAccount, nextProfile.cover.revision ?? null);
      if (!mountedRef.current || activeAccountRef.current !== targetAccount) return;
      if (url) setCoverUrl(url);
    },
    [ownCover],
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
        setLoading((prev) => prev || profileRef.current === null);
      }
      setError("");
      try {
        const next = await connection.session.client.ownProfile(targetAccount, {
          refresh: forceRefresh,
          signal: controller.signal,
        });
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== targetAccount || reqId !== requestIdRef.current) return;
        ownCover.rememberProfile(targetAccount, next);
        setProfile(next);
        broadcastOwnProfile(targetAccount, next, selfListenerRef.current);
        void syncCover(targetAccount, next);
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
    [connection.session.client, ownCover, syncCover],
  );

  useEffect(() => {
    mountedRef.current = true;
    profileAbortRef.current?.abort();
    refreshingRef.current = false;
    setRefreshing(false);
    setError("");
    if (!accountId) {
      setProfile(null);
      setCoverUrl(null);
      setLoading(false);
      return;
    }
    const cachedProfile = ownCover.peekProfile(accountId);
    const cachedCover = ownCover.peek(accountId);
    setProfile(cachedProfile);
    setCoverUrl(cachedCover);
    setLoading(cachedProfile === null);
    const offCover = ownCover.subscribe(accountId, () => {
      if (!mountedRef.current || activeAccountRef.current !== accountId) return;
      setCoverUrl(ownCover.peek(accountId));
    });
    const controller = new AbortController();
    profileAbortRef.current = controller;
    const reqId = ++requestIdRef.current;
    void connection.session.client
      .ownProfile(accountId, { signal: controller.signal })
      .then((next) => {
        if (controller.signal.aborted || !mountedRef.current || activeAccountRef.current !== accountId || reqId !== requestIdRef.current) return;
        ownCover.rememberProfile(accountId, next);
        setProfile(next);
        void syncCover(accountId, next);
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
      offCover();
      controller.abort();
    };
  }, [accountId, connection.session.client, ownCover, syncCover]);

  useEffect(() => {
    const onExternalUpdate: ProfileListener = (changedAccount, next) => {
      if (!mountedRef.current || !accountId || changedAccount !== accountId) return;
      ownCover.rememberProfile(accountId, next);
      setProfile(next);
      void syncCover(accountId, next);
    };
    selfListenerRef.current = onExternalUpdate;
    listeners.add(onExternalUpdate);
    return () => {
      listeners.delete(onExternalUpdate);
      if (selfListenerRef.current === onExternalUpdate) selfListenerRef.current = null;
    };
  }, [accountId, ownCover, syncCover]);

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
          ownCover.rememberProfile(accountId, next);
          setProfile(next);
          broadcastOwnProfile(accountId, next, selfListenerRef.current);
          void syncCover(accountId, next);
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
  }, [accountId, connection.session, ownCover, syncCover]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      profileAbortRef.current?.abort();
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
        ownCover.rememberProfile(targetAccount, updated);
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
    [accountId, connection.session, ownCover],
  );

  const uploadAvatar = useCallback(
    async (bytes: Uint8Array, contentType = "image/jpeg"): Promise<OwnProfileView> => {
      if (!accountId) throw new Error("No active account");
      const targetAccount = accountId;
      setSaving(true);
      setError("");
      try {
        const updated = await connection.session.client.updateOwnAvatar(targetAccount, bytes, contentType);
        ownCover.rememberProfile(targetAccount, updated);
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
    [accountId, connection.avatars, connection.session, ownCover, ownUsername],
  );

  const uploadCover = useCallback(
    async (bytes: Uint8Array, options: { contentType?: string; offset?: number } = {}): Promise<OwnProfileView> => {
      if (!accountId) throw new Error("No active account");
      const targetAccount = accountId;
      setSaving(true);
      setError("");
      try {
        const updated = await connection.session.client.updateOwnCover(targetAccount, bytes, options);
        ownCover.rememberProfile(targetAccount, updated);
        if (mountedRef.current && activeAccountRef.current === targetAccount) setProfile(updated);
        let reloadPromise: Promise<string | null>;
        if (updated.cover.available) {
          reloadPromise = ownCover.load(targetAccount, updated.cover.revision ?? null, { force: true });
        } else {
          ownCover.remove(targetAccount);
          reloadPromise = Promise.resolve(null);
        }
        broadcastOwnProfile(targetAccount, updated, selfListenerRef.current);
        const nextUrl = await reloadPromise;
        if (mountedRef.current && activeAccountRef.current === targetAccount) {
          if (!updated.cover.available) setCoverUrl(null);
          else if (nextUrl) setCoverUrl(nextUrl);
        }
        return updated;
      } catch (cause) {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setError(readableProfileError(cause));
        throw cause;
      } finally {
        if (mountedRef.current && activeAccountRef.current === targetAccount) setSaving(false);
      }
    },
    [accountId, connection.session.client, ownCover],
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
