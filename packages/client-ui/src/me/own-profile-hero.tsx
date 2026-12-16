import { Camera } from "lucide-react";
import { type ReactNode, useState } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import type { Account } from "../session.ts";
import { ImageCropDialog } from "./image-crop-dialog.tsx";
import { coverOffsetPercent } from "./profile-helpers.ts";
import type { OwnProfileHandle } from "./use-own-profile.ts";
import "./own-profile-hero.css";

/**
 * Shared own-account hero banner displaying the live Moments cover and own avatar,
 * with direct in-place editing for both. Rendered at the top of both the Me Hub
 * and the My Moments self album.
 */
export function OwnProfileHero({
  connection,
  accountId,
  account,
  ownProfile,
  subtitle,
  actions,
  footer,
  onChangeAvatar,
  onChangeCover,
}: {
  connection: Connection;
  accountId: string;
  account: Account | undefined;
  ownProfile: OwnProfileHandle;
  subtitle?: string;
  actions?: ReactNode;
  footer?: ReactNode;
  onChangeAvatar?: () => void;
  onChangeCover?: () => void;
}) {
  const [cropMode, setCropMode] = useState<"avatar" | "cover" | null>(null);
  const profile = ownProfile.profile;
  const ownUsername = profile?.username || account?.ownUsername || "";
  const displayName = profile?.nickname || account?.alias || accountId;
  const wechatId = profile?.alias || profile?.username || account?.ownUsername || "";
  const subline = subtitle ?? (profile?.signature?.trim() || "");
  const coverPos = `${coverOffsetPercent(profile?.cover.offset ?? 0)}%`;
  const currentAvatarUrl = ownUsername ? connection.avatars.get(accountId, ownUsername) : "";

  return (
    <>
      <section className="own-hero" aria-label={displayName}>
        <div className="own-hero-cover">
          {ownProfile.coverUrl && (
            <img className="own-hero-cover-img" src={ownProfile.coverUrl} alt={t("me.coverAlt")} style={{ objectPosition: `50% ${coverPos}` }} />
          )}
          <div className="own-hero-cover-scrim" aria-hidden="true" />
          <button
            type="button"
            className="own-hero-cover-btn"
            disabled={ownProfile.saving}
            onClick={() => (onChangeCover ? onChangeCover() : setCropMode("cover"))}
          >
            <Camera size={14} strokeWidth={1.9} aria-hidden="true" />
            <span>{t("me.changeCover")}</span>
          </button>
        </div>

        <div className="own-hero-body">
          <div className="own-hero-identity">
            <button
              type="button"
              className="own-hero-avatar-btn"
              aria-label={t("me.changeAvatar")}
              title={t("me.changeAvatar")}
              disabled={ownProfile.saving}
              onClick={() => (onChangeAvatar ? onChangeAvatar() : setCropMode("avatar"))}
            >
              <span className="own-hero-avatar-clip">
                <HubAvatar connection={connection} account={accountId} username={ownUsername} name={displayName} />
              </span>
              <span className="own-hero-avatar-badge" aria-hidden="true">
                <Camera size={13} strokeWidth={2} />
              </span>
            </button>

            <div className="own-hero-copy">
              <div className="own-hero-name-row">
                <h2 className="own-hero-name">{emojiText(displayName)}</h2>
                {wechatId && <span className="own-hero-id">{t("me.wechatIdBadge", { id: wechatId })}</span>}
              </div>
              {subline && <p className="own-hero-sub">{emojiText(subline)}</p>}
            </div>
          </div>

          {actions && <div className="own-hero-actions">{actions}</div>}
        </div>

        {footer && <div className="own-hero-footer">{footer}</div>}
      </section>

      {cropMode && (
        <ImageCropDialog
          mode={cropMode}
          initialSrc={cropMode === "avatar" ? currentAvatarUrl : ownProfile.coverUrl}
          onSave={async (bytes, contentType, offset) => {
            if (cropMode === "avatar") {
              await ownProfile.uploadAvatar(bytes, contentType);
            } else {
              await ownProfile.uploadCover(bytes, { contentType: "image/jpeg", offset });
            }
          }}
          onClose={() => setCropMode(null)}
        />
      )}
    </>
  );
}
