import type { NativeContact } from "@agent-wechat/shared";
import { Check, X } from "lucide-react";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import type { Account } from "../session.ts";
import { MomentComposerDialog } from "./moment-composer.tsx";
import type { MomentComposerPrefill } from "./moment-composer-state.ts";
import { MomentPostController } from "./moment-post-store.ts";
import "./moment-composer.css";

export type MomentComposerContextValue = {
  openComposer: (prefill?: MomentComposerPrefill) => void;
  postController: MomentPostController;
  onPublished: (listener: (info: { momentId?: string; profileError?: string }) => void) => () => void;
  onDeleted: (listener: (postId: string) => void) => () => void;
  notifyDeleted: (postId: string, profileError?: string | null) => void;
};

const MomentComposerContext = createContext<MomentComposerContextValue | null>(null);

export const useMomentComposer = () => useContext(MomentComposerContext);

/**
 * Provides route-independent `MomentComposerDialog` access to Moments, Chats (`MessageActions`),
 * and Favorites (`FavoriteDetail`), keeping scroll positions intact and sharing one durable
 * `MomentPostController` per signed-in account.
 */
export function MomentComposerProvider({
  connection,
  accountId,
  account,
  contacts,
  here,
  children,
}: {
  connection: Connection;
  accountId: string | null;
  account: Account | undefined;
  contacts: readonly NativeContact[];
  here: { server: string; account: string };
  children: ReactNode;
}) {
  const [composerSession, setComposerSession] = useState<{ key: number; prefill?: MomentComposerPrefill } | null>(null);
  const [toast, setToast] = useState<string>("");
  const publishedListeners = useRef(new Set<(info: { momentId?: string; profileError?: string }) => void>());
  const deletedListeners = useRef(new Set<(postId: string) => void>());

  const activeAccount = accountId ?? "";

  const postController = useMemo(() => {
    if (!activeAccount) return null;
    return new MomentPostController({
      client: connection.session.client,
      storage: connection.cache,
      onEvent: connection.session.onEvent,
      account: activeAccount,
      autoStart: false,
      onPublished: (info) => {
        setToast(info.profileError ? t("moments.postPublishedProfileWarning") : t("moments.postPublished"));
        for (const listener of publishedListeners.current) listener(info);
      },
    });
  }, [connection, activeAccount]);

  useEffect(() => {
    if (!postController) return;
    postController.start();
    return () => postController.stop();
  }, [postController]);

  const previousAccount = useRef(activeAccount);
  useEffect(() => {
    if (previousAccount.current !== activeAccount) {
      previousAccount.current = activeAccount;
      setComposerSession(null);
      setToast("");
    }
  }, [activeAccount]);

  useEffect(() => {
    if (!toast) return;
    const timer = setTimeout(() => setToast(""), 4200);
    return () => clearTimeout(timer);
  }, [toast]);

  const openComposer = useCallback((prefill?: MomentComposerPrefill) => {
    setComposerSession((prev) => ({ key: (prev?.key ?? 0) + 1, prefill }));
  }, []);

  const onPublished = useCallback((listener: (info: { momentId?: string; profileError?: string }) => void) => {
    publishedListeners.current.add(listener);
    return () => {
      publishedListeners.current.delete(listener);
    };
  }, []);

  const onDeleted = useCallback((listener: (postId: string) => void) => {
    deletedListeners.current.add(listener);
    return () => {
      deletedListeners.current.delete(listener);
    };
  }, []);

  const notifyDeleted = useCallback((postId: string, profileError?: string | null) => {
    if (profileError) setToast(t("moments.deletePostProfileWarning"));
    for (const listener of deletedListeners.current) listener(postId);
  }, []);

  const value = useMemo<MomentComposerContextValue | null>(
    () =>
      postController
        ? {
            openComposer,
            postController,
            onPublished,
            onDeleted,
            notifyDeleted,
          }
        : null,
    [postController, openComposer, onPublished, onDeleted, notifyDeleted],
  );

  const openOwnAlbum = useCallback(() => {
    if (!account?.ownUsername) return;
    router.push({ name: "moment-album", ...here, username: account.ownUsername });
  }, [account?.ownUsername, here]);

  return (
    <MomentComposerContext.Provider value={value}>
      {children}
      {composerSession && postController && activeAccount && (
        <MomentComposerDialog
          key={`${activeAccount}:${composerSession.key}`}
          connection={connection}
          accountId={activeAccount}
          account={account}
          contacts={contacts}
          postController={postController}
          prefill={composerSession.prefill}
          onOpenOwnAlbum={openOwnAlbum}
          onClose={() => setComposerSession(null)}
        />
      )}
      {toast && (
        <div className="moments-toast" role="status" aria-live="polite">
          <Check size={14} strokeWidth={2.2} aria-hidden="true" />
          <span>{toast}</span>
          <button type="button" aria-label={t("moments.dismiss")} onClick={() => setToast("")}>
            <X size={13} aria-hidden="true" />
          </button>
        </div>
      )}
    </MomentComposerContext.Provider>
  );
}
