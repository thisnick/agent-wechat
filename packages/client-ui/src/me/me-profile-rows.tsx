import type { OwnProfileGender, OwnProfilePatchInput, OwnProfileView } from "@agent-wechat/shared";
import { Check, Copy, QrCode } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import {
  formatProfileRegion,
  halfWidthUnits,
  MAX_NICKNAME_BYTES,
  MAX_PAT_SUFFIX_BYTES,
  MAX_REGION_PART_BYTES,
  MAX_SIGNATURE_UNITS,
  utf8ByteLength,
} from "./profile-helpers.ts";

type EditableField = "nickname" | "region" | "signature" | "patSuffix" | null;

/** Grouped personal-profile rows with inline editors for Me Hub. */
export function MeProfileRows({
  connection,
  accountId,
  profile,
  coverUrl,
  saving,
  onSave,
  onOpenAvatar,
  onOpenCover,
  onOpenQr,
}: {
  connection: Connection;
  accountId: string;
  profile: OwnProfileView;
  coverUrl: string | null;
  saving: boolean;
  onSave: (patch: OwnProfilePatchInput) => Promise<OwnProfileView>;
  onOpenAvatar: () => void;
  onOpenCover: () => void;
  onOpenQr: () => void;
}) {
  const [editing, setEditing] = useState<EditableField>(null);
  const [nickDraft, setNickDraft] = useState("");
  const [sigDraft, setSigDraft] = useState("");
  const [patDraft, setPatDraft] = useState("");
  const [countryDraft, setCountryDraft] = useState("");
  const [provinceDraft, setProvinceDraft] = useState("");
  const [cityDraft, setCityDraft] = useState("");
  const [copiedId, setCopiedId] = useState(false);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (copyTimer.current) clearTimeout(copyTimer.current);
    },
    [],
  );

  function openEditor(field: Exclude<EditableField, null>) {
    if (editing === field) {
      setEditing(null);
      return;
    }
    if (field === "nickname") setNickDraft(profile.nickname);
    if (field === "signature") setSigDraft(profile.signature);
    if (field === "patSuffix") setPatDraft(profile.patSuffix);
    if (field === "region") {
      setCountryDraft(profile.region.country);
      setProvinceDraft(profile.region.province);
      setCityDraft(profile.region.city);
    }
    setEditing(field);
  }

  async function submitPatch(patch: OwnProfilePatchInput) {
    try {
      await onSave(patch);
      setEditing(null);
    } catch {
      // Error banner is shown by MeWorkspace.
    }
  }

  function copyWechatId() {
    const value = profile.alias || profile.username;
    if (!value || !navigator.clipboard?.writeText) return;
    void navigator.clipboard
      .writeText(value)
      .then(() => {
        setCopiedId(true);
        if (copyTimer.current) clearTimeout(copyTimer.current);
        copyTimer.current = setTimeout(() => setCopiedId(false), 2000);
      })
      .catch(() => {});
  }

  const nickTrimmed = nickDraft.trim();
  const nickBytes = utf8ByteLength(nickTrimmed);
  const nickInvalid = !nickTrimmed || nickBytes > MAX_NICKNAME_BYTES;
  const sigUnits = halfWidthUnits(sigDraft);
  const sigOver = sigUnits > MAX_SIGNATURE_UNITS;
  const patBytes = utf8ByteLength(patDraft);
  const patOver = patBytes > MAX_PAT_SUFFIX_BYTES;
  const regionTrimmed = { country: countryDraft.trim(), province: provinceDraft.trim(), city: cityDraft.trim() };
  const regionOver =
    utf8ByteLength(regionTrimmed.country) > MAX_REGION_PART_BYTES ||
    utf8ByteLength(regionTrimmed.province) > MAX_REGION_PART_BYTES ||
    utf8ByteLength(regionTrimmed.city) > MAX_REGION_PART_BYTES;
  const regionUnchanged =
    regionTrimmed.country === profile.region.country && regionTrimmed.province === profile.region.province && regionTrimmed.city === profile.region.city;
  const regionLabel = formatProfileRegion(profile.region);
  const wechatId = profile.alias || profile.username;
  const genderLocked = profile.gender !== "unspecified";

  return (
    <section className="me-card" aria-label={t("me.personalProfileTab")}>
      <div className="me-row">
        <span className="me-row-label">{t("me.profilePhoto")}</span>
        <div className="me-row-main">
          <span className="me-row-thumb">
            <HubAvatar connection={connection} account={accountId} username={profile.username} name={profile.nickname || profile.username} />
          </span>
          <button type="button" className="me-row-link" disabled={saving} onClick={onOpenAvatar}>
            {t("me.change")}
          </button>
        </div>
      </div>

      <div className="me-row">
        <span className="me-row-label">{t("me.momentsCover")}</span>
        <div className="me-row-main">
          {coverUrl ? (
            <span className="me-row-cover-thumb">
              <img src={coverUrl} alt={t("me.coverAlt")} />
            </span>
          ) : (
            <span className="me-row-value is-empty">{t("me.notSet")}</span>
          )}
          <button type="button" className="me-row-link" disabled={saving} onClick={onOpenCover}>
            {t("me.change")}
          </button>
        </div>
      </div>

      <div className="me-row">
        <span className="me-row-label">{t("me.name")}</span>
        <div className="me-row-main">
          <span className="me-row-value">{emojiText(profile.nickname || profile.username)}</span>
          <button type="button" className="me-row-link" disabled={saving} onClick={() => openEditor("nickname")}>
            {editing === "nickname" ? t("me.cancel") : t("me.edit")}
          </button>
        </div>
      </div>
      {editing === "nickname" && (
        <div className="me-editor">
          <div className="me-editor-row">
            <input
              type="text"
              className="me-input"
              aria-label={t("me.name")}
              value={nickDraft}
              disabled={saving}
              onChange={(event) => setNickDraft(event.target.value)}
            />
            <div className="me-editor-actions">
              <button
                type="button"
                className="me-btn is-primary"
                disabled={saving || nickInvalid || nickTrimmed === profile.nickname}
                onClick={() => void submitPatch({ nickname: nickTrimmed })}
              >
                {t("me.save")}
              </button>
              <button type="button" className="me-btn is-secondary" disabled={saving} onClick={() => setEditing(null)}>
                {t("me.cancel")}
              </button>
            </div>
          </div>
          <div className="me-editor-meta">
            <span>{t("me.nameHint")}</span>
            <span className={`me-counter${nickBytes > MAX_NICKNAME_BYTES ? " is-over" : ""}`}>
              {t("me.byteCounter", { count: nickBytes, max: MAX_NICKNAME_BYTES })}
            </span>
          </div>
        </div>
      )}

      <div className="me-row">
        <span className="me-row-label">{t("me.wechatId")}</span>
        <div className="me-row-main">
          <div>
            <span className="me-row-value">{wechatId}</span>
            <span className="me-row-note">{t("me.wechatIdMobileOnly")}</span>
          </div>
          <button type="button" className="me-row-link" onClick={copyWechatId}>
            {copiedId ? <Check size={14} strokeWidth={2} aria-hidden="true" /> : <Copy size={14} strokeWidth={1.8} aria-hidden="true" />}
            <span>{copiedId ? t("me.copied") : t("me.copy")}</span>
          </button>
        </div>
      </div>

      <div className="me-row">
        <span className="me-row-label">{t("me.myQrCode")}</span>
        <div className="me-row-main">
          <span className="me-row-value is-empty">{t("me.qrRowHint")}</span>
          <button type="button" className="me-row-link" onClick={onOpenQr}>
            <QrCode size={14} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("me.viewQr")}</span>
          </button>
        </div>
      </div>

      <div className="me-row">
        <span className="me-row-label">{t("me.gender")}</span>
        <div className="me-row-main">
          <div>
            <fieldset className="me-gender-pills" aria-label={t("me.gender")}>
              {(["male", "female"] as const).map((choice: OwnProfileGender) => (
                <button
                  key={choice}
                  type="button"
                  className={`me-gender-pill${profile.gender === choice ? " is-selected" : ""}`}
                  aria-pressed={profile.gender === choice}
                  disabled={saving}
                  onClick={() => {
                    if (profile.gender !== choice) void submitPatch({ gender: choice });
                  }}
                >
                  {choice === "male" ? t("me.genderMale") : t("me.genderFemale")}
                </button>
              ))}
            </fieldset>
            <span className="me-row-note">{genderLocked ? t("me.genderLockedHint") : t("me.notSet")}</span>
          </div>
        </div>
      </div>

      <div className="me-row">
        <span className="me-row-label">{t("me.region")}</span>
        <div className="me-row-main">
          <span className={`me-row-value${regionLabel ? "" : " is-empty"}`}>{regionLabel || t("me.notSet")}</span>
          <button type="button" className="me-row-link" disabled={saving} onClick={() => openEditor("region")}>
            {editing === "region" ? t("me.cancel") : t("me.edit")}
          </button>
        </div>
      </div>
      {editing === "region" && (
        <div className="me-editor">
          <div className="me-region-grid">
            <input
              type="text"
              className="me-input"
              aria-label={t("me.regionCountry")}
              placeholder={t("me.regionCountryPlaceholder")}
              value={countryDraft}
              disabled={saving}
              onChange={(event) => setCountryDraft(event.target.value)}
            />
            <input
              type="text"
              className="me-input"
              aria-label={t("me.regionProvince")}
              placeholder={t("me.regionProvincePlaceholder")}
              value={provinceDraft}
              disabled={saving}
              onChange={(event) => setProvinceDraft(event.target.value)}
            />
            <input
              type="text"
              className="me-input"
              aria-label={t("me.regionCity")}
              placeholder={t("me.regionCityPlaceholder")}
              value={cityDraft}
              disabled={saving}
              onChange={(event) => setCityDraft(event.target.value)}
            />
          </div>
          <div className="me-editor-meta">
            <span>{t("me.regionHint")}</span>
            <div className="me-editor-actions">
              {regionLabel && (
                <button
                  type="button"
                  className="me-btn is-secondary"
                  disabled={saving}
                  onClick={() => void submitPatch({ region: { country: "", province: "", city: "" } })}
                >
                  {t("me.clear")}
                </button>
              )}
              <button
                type="button"
                className="me-btn is-primary"
                disabled={saving || regionOver || regionUnchanged}
                onClick={() => void submitPatch({ region: regionTrimmed })}
              >
                {t("me.save")}
              </button>
            </div>
          </div>
        </div>
      )}

      <div className="me-row">
        <span className="me-row-label">{t("me.signature")}</span>
        <div className="me-row-main">
          <span className={`me-row-value${profile.signature ? "" : " is-empty"}`}>{profile.signature ? emojiText(profile.signature) : t("me.notSet")}</span>
          <button type="button" className="me-row-link" disabled={saving} onClick={() => openEditor("signature")}>
            {editing === "signature" ? t("me.cancel") : t("me.edit")}
          </button>
        </div>
      </div>
      {editing === "signature" && (
        <div className="me-editor">
          <textarea
            className="me-textarea"
            aria-label={t("me.signature")}
            placeholder={t("me.signaturePlaceholder")}
            value={sigDraft}
            disabled={saving}
            onChange={(event) => setSigDraft(event.target.value)}
          />
          <div className="me-editor-meta">
            <span className={`me-counter${sigOver ? " is-over" : ""}`}>{t("me.signatureCounter", { count: sigUnits, max: MAX_SIGNATURE_UNITS })}</span>
            <div className="me-editor-actions">
              <button type="button" className="me-btn is-secondary" disabled={saving} onClick={() => setEditing(null)}>
                {t("me.cancel")}
              </button>
              <button
                type="button"
                className="me-btn is-primary"
                disabled={saving || sigOver || sigDraft.trim() === profile.signature}
                onClick={() => void submitPatch({ signature: sigDraft.trim() })}
              >
                {t("me.save")}
              </button>
            </div>
          </div>
        </div>
      )}

      <div className="me-row">
        <span className="me-row-label">{t("me.tickle")}</span>
        <div className="me-row-main">
          <div>
            <span className={`me-row-value${profile.patSuffix ? "" : " is-empty"}`}>{profile.patSuffix || t("me.notSet")}</span>
            {profile.patSuffix && <span className="me-row-note">{t("me.ticklePreview", { suffix: profile.patSuffix })}</span>}
          </div>
          <button type="button" className="me-row-link" disabled={saving} onClick={() => openEditor("patSuffix")}>
            {editing === "patSuffix" ? t("me.cancel") : t("me.edit")}
          </button>
        </div>
      </div>
      {editing === "patSuffix" && (
        <div className="me-editor">
          <div className="me-editor-row">
            <input
              type="text"
              className="me-input"
              aria-label={t("me.tickle")}
              placeholder={t("me.ticklePlaceholder")}
              value={patDraft}
              disabled={saving}
              onChange={(event) => setPatDraft(event.target.value)}
            />
            <div className="me-editor-actions">
              <button
                type="button"
                className="me-btn is-primary"
                disabled={saving || patOver || patDraft.trim() === profile.patSuffix}
                onClick={() => void submitPatch({ patSuffix: patDraft.trim() })}
              >
                {t("me.save")}
              </button>
              <button type="button" className="me-btn is-secondary" disabled={saving} onClick={() => setEditing(null)}>
                {t("me.cancel")}
              </button>
            </div>
          </div>
          <div className="me-editor-meta">
            <span>{patDraft.trim() ? t("me.ticklePreview", { suffix: patDraft.trim() }) : t("me.tickleClearHint")}</span>
            <span className={`me-counter${patOver ? " is-over" : ""}`}>{t("me.byteCounter", { count: patBytes, max: MAX_PAT_SUFFIX_BYTES })}</span>
          </div>
        </div>
      )}
    </section>
  );
}
