import { useEffect, useId, useRef, useState } from "react";
import { CircleAlert } from "lucide-react";
import { NativeApiError, type LocationCoordinateSystem, type LocationSendRequest, type NativeSendIntent } from "@agent-wechat/shared";
import { isDefiniteAdmissionRefusal, isUnreceivedSendNotFound } from "./admission-errors.ts";
import type { Connection } from "./connection.ts";
import { ContactCardSendError, waitContactCardSend } from "./contact-card-helpers.ts";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { readableError } from "./readable-error.ts";
import { validateLocationDraft } from "./send-location-helpers.ts";
import { pause } from "./session.ts";
import { Button } from "./ui.tsx";
import "./send-location-dialog.css";

type LocationSendAttempt = {
  key: string;
  sendId?: string;
  submitted: boolean;
};

function isSendIntentReceipt(value: unknown): value is NativeSendIntent {
  return Boolean(value && typeof value === "object" && "id" in value && "state" in value && "clientId" in value);
}

function formatUncertainLocationError(cause: unknown): string {
  if (cause instanceof NativeApiError) {
    if (cause.status === 403) return t("sendLocation.permissionDenied");
    if (cause.status >= 400 && cause.status < 500 && cause.status !== 408 && cause.status !== 429) {
      return readableError(cause);
    }
  }
  return t("sendLocation.sendUncertain");
}

/** Modal dialog for sending a static location pin (type 48) to the active conversation. */
export function SendLocationDialog({ connection, account, threadId, close }: { connection: Connection; account: string; threadId: string; close: () => void }) {
  const titleId = useId();
  const nameId = useId();
  const addressId = useId();
  const latId = useId();
  const lngId = useId();

  const abortRef = useRef<AbortController | null>(null);
  const nameInputRef = useRef<HTMLInputElement>(null);
  // One idempotency key per attempt; preserved across uncertain outcomes so retries never duplicate pins.
  const attemptRef = useRef<LocationSendAttempt>({ key: crypto.randomUUID(), submitted: false });

  const [name, setName] = useState("");
  const [address, setAddress] = useState("");
  const [latitude, setLatitude] = useState("");
  const [longitude, setLongitude] = useState("");
  const [coordinateSystem, setCoordinateSystem] = useState<LocationCoordinateSystem>("wgs84");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [uncertain, setUncertain] = useState(false);

  useEffect(() => {
    return () => {
      abortRef.current?.abort();
    };
  }, []);

  const inputsDisabled = busy || uncertain;

  async function submit() {
    if (busy) return;
    const checked = validateLocationDraft({ name, address, latitude, longitude, coordinateSystem });
    if (!checked.ok) {
      setError(checked.error);
      setUncertain(false);
      return;
    }

    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setBusy(true);
    setError("");

    const request: LocationSendRequest = {
      kind: "location",
      threadId,
      ...checked.value,
    };

    const wasPreviouslySubmitted = attemptRef.current.submitted;
    const hadSendId = Boolean(attemptRef.current.sendId);
    const checkingUncertain = uncertain || wasPreviouslySubmitted;

    try {
      const client = connection.session.client;
      let intent: NativeSendIntent;
      if (attemptRef.current.sendId) {
        intent = await client.send(account, attemptRef.current.sendId, controller.signal);
      } else if (checkingUncertain) {
        // Read-only lookup: never re-POST /sends on "Check status" because the hub may not have received the first call.
        const receipt = await client.sendByKey(account, attemptRef.current.key);
        if (controller.signal.aborted) return;
        if (!isSendIntentReceipt(receipt)) {
          throw new ContactCardSendError(t("sendLocation.sendUncertain"), false);
        }
        intent = receipt;
      } else {
        attemptRef.current.submitted = true;
        intent = await client.sendLocation(account, request, attemptRef.current.key, controller.signal);
      }
      if (controller.signal.aborted) return;
      attemptRef.current.sendId = intent.id;
      await waitContactCardSend(client, account, intent, {
        signal: controller.signal,
        pause,
        formatErrorCode: (code) => readableError(new NativeApiError(409, code)),
        fallbackMessage: t("sendLocation.sendUncertain"),
      });
      if (!controller.signal.aborted) {
        attemptRef.current = { key: crypto.randomUUID(), submitted: false };
        void connection.session.refresh().catch(() => {});
        close();
      }
    } catch (cause) {
      if (controller.signal.aborted) return;
      if (checkingUncertain && !hadSendId && isUnreceivedSendNotFound(cause)) {
        // Hub confirmed no send exists for this key; safe to unlock and let the user explicitly send again.
        attemptRef.current = { key: crypto.randomUUID(), submitted: false };
        setUncertain(false);
        setError(t("sendLocation.notReceived"));
      } else if (cause instanceof ContactCardSendError && cause.retryable) {
        attemptRef.current = { key: crypto.randomUUID(), submitted: false };
        setUncertain(false);
        setError(cause.message);
      } else if (!wasPreviouslySubmitted && !hadSendId && isDefiniteAdmissionRefusal(cause)) {
        attemptRef.current = { key: crypto.randomUUID(), submitted: false };
        setUncertain(false);
        setError(cause instanceof NativeApiError && cause.status === 403 ? t("sendLocation.permissionDenied") : readableError(cause));
      } else {
        setUncertain(true);
        setError(formatUncertainLocationError(cause));
      }
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  return (
    <Dialog
      className="send-location-dialog"
      size="sm"
      labelledBy={titleId}
      busy={busy}
      closeDisabled={busy}
      closeOnBackdrop={false}
      initialFocusRef={nameInputRef}
      onClose={close}
    >
      <ModalHeader title={t("sendLocation.title")} titleId={titleId} onClose={close} closeLabel={t("contactsUi.close")} closeDisabled={busy} />

      <form
        className="loc-form-grid"
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <div className="loc-field">
          <label htmlFor={nameId}>{t("sendLocation.nameLabel")}</label>
          <input
            ref={nameInputRef}
            id={nameId}
            type="text"
            value={name}
            disabled={inputsDisabled}
            placeholder={t("sendLocation.namePlaceholder")}
            onChange={(event) => {
              setName(event.target.value.replace(/[\r\n]+/g, " "));
              setError("");
            }}
          />
        </div>

        <div className="loc-field">
          <label htmlFor={addressId}>
            <span>{t("sendLocation.addressLabel")}</span>
            <span className="loc-optional">{t("sendLocation.optionalTag")}</span>
          </label>
          <input
            id={addressId}
            type="text"
            value={address}
            disabled={inputsDisabled}
            placeholder={t("sendLocation.addressPlaceholder")}
            onChange={(event) => {
              setAddress(event.target.value.replace(/[\r\n]+/g, " "));
              setError("");
            }}
          />
        </div>

        <div className="loc-coords-row">
          <div className="loc-field">
            <label htmlFor={latId}>{t("sendLocation.latitudeLabel")}</label>
            <input
              id={latId}
              type="text"
              inputMode="decimal"
              value={latitude}
              disabled={inputsDisabled}
              placeholder={t("sendLocation.latitudePlaceholder")}
              onChange={(event) => {
                setLatitude(event.target.value);
                setError("");
              }}
            />
          </div>
          <div className="loc-field">
            <label htmlFor={lngId}>{t("sendLocation.longitudeLabel")}</label>
            <input
              id={lngId}
              type="text"
              inputMode="decimal"
              value={longitude}
              disabled={inputsDisabled}
              placeholder={t("sendLocation.longitudePlaceholder")}
              onChange={(event) => {
                setLongitude(event.target.value);
                setError("");
              }}
            />
          </div>
        </div>

        <div className="loc-cs-row">
          <span className="loc-cs-label">
            <span>{t("sendLocation.coordinatesLabel")}</span>
            <InfoPopover label={t("sendLocation.coordSystemLabel")} placement="top" align="start">
              {t("sendLocation.coordSystemHelp")}
            </InfoPopover>
          </span>
          <fieldset className="loc-seg" aria-label={t("sendLocation.coordSystemLabel")}>
            <button
              type="button"
              className={coordinateSystem === "wgs84" ? "is-active" : undefined}
              aria-pressed={coordinateSystem === "wgs84"}
              disabled={inputsDisabled}
              onClick={() => {
                setCoordinateSystem("wgs84");
                setError("");
              }}
            >
              {t("sendLocation.wgs84")}
            </button>
            <button
              type="button"
              className={coordinateSystem === "gcj02" ? "is-active" : undefined}
              aria-pressed={coordinateSystem === "gcj02"}
              disabled={inputsDisabled}
              onClick={() => {
                setCoordinateSystem("gcj02");
                setError("");
              }}
            >
              {t("sendLocation.gcj02")}
            </button>
          </fieldset>
        </div>

        {error && (
          <div className={`loc-error-box${uncertain ? " is-uncertain" : ""}`} role="alert">
            <CircleAlert size={14} aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        <div className="loc-dialog-foot">
          <button type="button" className="secondary" disabled={busy} onClick={close}>
            {t("contactsUi.cancel")}
          </button>
          <button type="submit" className="primary" disabled={busy}>
            {busy && <Spinner size="xs" tone="current" />}
            <span>{busy ? t("sendLocation.sending") : uncertain ? t("sendLocation.checkStatus") : t("sendLocation.send")}</span>
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** Composer toolbar button opening the Send Location dialog. */
export function LocationPinStarter({
  connection,
  account,
  threadId,
  enabled,
}: {
  connection: Connection;
  account: string;
  threadId: string;
  enabled: boolean;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button icon="map-pin" label={t("sendLocation.title")} disabled={!enabled} onClick={() => setOpen(true)} />
      {open && <SendLocationDialog connection={connection} account={account} threadId={threadId} close={() => setOpen(false)} />}
    </>
  );
}
