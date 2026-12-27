import type { NativeContactLabel } from "@agent-wechat/shared";
import { AlertCircle, Plus, QrCode, RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { useMomentComposer } from "../moments/moment-composer-context.tsx";
import "../primitives/spinner.css";
import { router } from "../router.ts";
import type { Account, SessionState } from "../session.ts";
import { ImageCropDialog } from "./image-crop-dialog.tsx";
import { MeMomentsPanel } from "./me-moments-panel.tsx";
import { MeProfileRows } from "./me-profile-rows.tsx";
import { MeStatusCard } from "./me-status-card.tsx";
import { OwnProfileHero } from "./own-profile-hero.tsx";
import { OwnQrDialog } from "./own-qr-dialog.tsx";
import { OwnStatusDialog } from "./own-status-dialog.tsx";
import { useOwnProfile } from "./use-own-profile.ts";
import { useOwnStatus } from "./use-own-status.ts";
import "./me-workspace.css";

type MeTab = "profile" | "moments";

/** Unified "Me" Hub workspace combining Personal Profile editing, QR code and My Moments. */
export function MeWorkspace({
  connection,
  state,
  account,
  here,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  here: { server: string; account: string };
}) {
  const accountId = state.account;
  const connected = account?.authenticated !== false && state.connected && !state.reconnecting && !state.signInRequired;
  const ownProfile = useOwnProfile(connection, accountId, account?.ownUsername);
  const ownStatus = useOwnStatus(connection, accountId, connected);
  const composer = useMomentComposer();
  const [activeTab, setActiveTab] = useState<MeTab>("profile");
  const [qrOpen, setQrOpen] = useState(false);
  const [statusDialogOpen, setStatusDialogOpen] = useState(false);
  const [contactLabels, setContactLabels] = useState<NativeContactLabel[]>([]);
  const [rowCropMode, setRowCropMode] = useState<"avatar" | "cover" | null>(null);

  useEffect(() => {
    setStatusDialogOpen(false);
    if (!accountId) {
      setContactLabels([]);
      return;
    }
    const controller = new AbortController();
    void connection.session.client
      .contactLabels(accountId, controller.signal)
      .then((res) => {
        if (!controller.signal.aborted) setContactLabels(res.items);
      })
      .catch(() => {});
    return () => controller.abort();
  }, [accountId, connection.session.client]);

  if (!accountId) return null;

  const ownUsername = ownProfile.profile?.username || account?.ownUsername || "";
  const displayName = ownProfile.profile?.nickname || account?.alias || accountId;
  const currentAvatarUrl = ownUsername ? connection.avatars.get(accountId, ownUsername) : "";
  const isRefreshing = ownProfile.refreshing || ownStatus.refreshing;

  return (
    <main className="workspace me-workspace moments-workspace">
      <header className="me-topbar">
        <div className="me-topbar-left">
          <h1 className="me-topbar-title">{t("me.title")}</h1>
        </div>
        <div className="me-topbar-right">
          {composer && (
            <button type="button" className="moments-new-post-btn" aria-label={t("moments.newPost")} onClick={() => composer.openComposer()}>
              <Plus size={15} strokeWidth={2.2} aria-hidden="true" />
              <span className="moments-new-post-label">{t("moments.newPost")}</span>
            </button>
          )}
          <button
            type="button"
            className={`me-icon-btn${isRefreshing ? " is-spinning" : ""}`}
            aria-label={t("me.refresh")}
            disabled={isRefreshing}
            onClick={() => {
              void ownProfile.refresh();
              void ownStatus.refresh();
            }}
          >
            <RefreshCw size={16} strokeWidth={1.8} />
          </button>
        </div>
      </header>

      <div className="me-scroll">
        <div className="me-column">
          <OwnProfileHero
            connection={connection}
            accountId={accountId}
            account={account}
            ownProfile={ownProfile}
            onChangeAvatar={() => setRowCropMode("avatar")}
            onChangeCover={() => setRowCropMode("cover")}
            actions={
              <button type="button" className="own-hero-action-btn" onClick={() => setQrOpen(true)}>
                <QrCode size={15} strokeWidth={1.8} aria-hidden="true" />
                <span>{t("me.myQrCode")}</span>
              </button>
            }
            footer={
              <div className="me-tabs" role="tablist" aria-label={t("me.sectionsLabel")}>
                <button
                  type="button"
                  role="tab"
                  className={`me-tab${activeTab === "profile" ? " is-active" : ""}`}
                  aria-selected={activeTab === "profile"}
                  onClick={() => setActiveTab("profile")}
                >
                  {t("me.personalProfileTab")}
                </button>
                <button
                  type="button"
                  role="tab"
                  className={`me-tab${activeTab === "moments" ? " is-active" : ""}`}
                  aria-selected={activeTab === "moments"}
                  disabled={!ownUsername}
                  onClick={() => setActiveTab("moments")}
                >
                  {t("me.myMomentsTab")}
                </button>
              </div>
            }
          />

          {ownProfile.error && (
            <div className="me-banner-error" role="alert">
              <AlertCircle size={15} strokeWidth={1.8} aria-hidden="true" />
              <span>{ownProfile.error}</span>
              <button type="button" className="me-row-link" onClick={() => void ownProfile.refresh()}>
                {t("me.retry")}
              </button>
            </div>
          )}

          {activeTab === "profile" ? (
            <>
              <MeStatusCard ownStatus={ownStatus} contacts={state.contacts} labels={contactLabels} onOpenEditor={() => setStatusDialogOpen(true)} />
              {ownProfile.loading && !ownProfile.profile ? (
                <div className="me-skeleton" role="status" aria-label={t("me.loadingProfile")} />
              ) : ownProfile.profile ? (
                <MeProfileRows
                  connection={connection}
                  accountId={accountId}
                  profile={ownProfile.profile}
                  coverUrl={ownProfile.coverUrl}
                  saving={ownProfile.saving}
                  onSave={ownProfile.updateProfile}
                  onOpenAvatar={() => setRowCropMode("avatar")}
                  onOpenCover={() => setRowCropMode("cover")}
                  onOpenQr={() => setQrOpen(true)}
                />
              ) : null}
            </>
          ) : ownUsername ? (
            <MeMomentsPanel
              connection={connection}
              accountId={accountId}
              ownUsername={ownUsername}
              contacts={state.contacts}
              account={account}
              onOpenAlbum={(author) => router.push({ name: "moment-album", ...here, username: author })}
              onOpenDetail={(postId) => router.push({ name: "moment-detail", ...here, postId })}
            />
          ) : null}
        </div>
      </div>

      {qrOpen && <OwnQrDialog connection={connection} accountId={accountId} displayName={displayName} onClose={() => setQrOpen(false)} />}

      {statusDialogOpen && (
        <OwnStatusDialog
          key={accountId}
          connection={connection}
          accountId={accountId}
          ownUsername={ownUsername}
          currentStatus={ownStatus.status}
          contacts={state.contacts}
          labels={contactLabels}
          onSave={ownStatus.setStatus}
          onClear={ownStatus.clearStatus}
          onRefresh={ownStatus.refresh}
          onClose={() => setStatusDialogOpen(false)}
        />
      )}

      {rowCropMode && (
        <ImageCropDialog
          mode={rowCropMode}
          initialSrc={rowCropMode === "avatar" ? currentAvatarUrl : ownProfile.coverUrl}
          onSave={async (bytes, contentType, offset) => {
            if (rowCropMode === "avatar") {
              await ownProfile.uploadAvatar(bytes, contentType);
            } else {
              await ownProfile.uploadCover(bytes, { contentType: "image/jpeg", offset });
            }
          }}
          onClose={() => setRowCropMode(null)}
        />
      )}
    </main>
  );
}
