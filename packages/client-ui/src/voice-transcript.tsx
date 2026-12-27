import type { NativeMessage } from "@agent-wechat/shared";
import { useEffect, useState, useSyncExternalStore } from "react";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { canTranscribeMessage, EMPTY_READING_ENTRY, effectiveTranscript } from "./message-reading.ts";
import { MessageText } from "./message-text.tsx";
import { Spinner } from "./primitives/spinner.tsx";

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_SNAPSHOT = () => EMPTY_READING_ENTRY;

/** The single inline "Text" / "Show text" pill on a voice note bubble. */
export function VoiceTranscriptButton({ message, connection }: { message: NativeMessage; connection: Connection }) {
  const store = connection.messageReading;
  const entry = useSyncExternalStore(
    store ? store.subscribe : NOOP_SUBSCRIBE,
    store ? () => store.entry(message.accountId, message.id) : EMPTY_SNAPSHOT,
    EMPTY_SNAPSHOT,
  );
  if (!store || !canTranscribeMessage(message)) return null;
  if (entry.transcribing || entry.transcriptError) return null;
  const transcript = effectiveTranscript(message, entry);
  if (transcript?.status === "failed") return null;
  if (transcript?.status === "done" && transcript.text.trim()) {
    if (!entry.transcriptHidden) return null;
    return (
      <button type="button" className="voice-inline-btn" onClick={() => store.showTranscript(message)}>
        {t("voiceTranscript.showText")}
      </button>
    );
  }
  return (
    <button type="button" className="voice-inline-btn" aria-label={t("voiceTranscript.convertToText")} onClick={() => void store.transcribe(message)}>
      {t("voiceTranscript.text")}
    </button>
  );
}

/** Inline transcript, loading, no-speech, or error panel inside a voice note bubble. */
export function VoiceTranscriptPanel({ message, connection }: { message: NativeMessage; connection: Connection }) {
  const store = connection.messageReading;
  const entry = useSyncExternalStore(
    store ? store.subscribe : NOOP_SUBSCRIBE,
    store ? () => store.entry(message.accountId, message.id) : EMPTY_SNAPSHOT,
    EMPTY_SNAPSHOT,
  );
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  useEffect(() => {
    store?.reconcileMessage(message);
  }, [store, message]);
  useEffect(() => {
    if (copyState === "idle") return;
    const timer = setTimeout(() => setCopyState("idle"), 1600);
    return () => clearTimeout(timer);
  }, [copyState]);
  if (!store || !canTranscribeMessage(message)) return null;

  if (entry.transcribing) {
    return (
      <div className="voice-transcript">
        <div className="voice-transcript-loading" role="status">
          <Spinner size="xs" tone="accent" />
          <span>{t("voiceTranscript.converting")}</span>
        </div>
      </div>
    );
  }

  if (entry.transcriptError) {
    return (
      <div className="voice-transcript">
        <div className="voice-transcript-error" role="alert">
          <span>{entry.transcriptError}</span>
          {entry.transcriptRetryable && (
            <button type="button" className="voice-transcript-link is-error-action" onClick={() => void store.transcribe(message)}>
              {t("voiceTranscript.retry")}
            </button>
          )}
        </div>
      </div>
    );
  }

  const transcript = effectiveTranscript(message, entry);
  if (!transcript) return null;

  if (transcript.status === "failed" || !transcript.text.trim()) {
    return (
      <div className="voice-transcript">
        <div className="voice-transcript-failed" role="status">
          <span>{entry.transcriptNoSpeechConfirmed ? t("voiceTranscript.noSpeech") : t("voiceTranscript.unavailable")}</span>
          <button type="button" className="voice-transcript-link" onClick={() => void store.transcribe(message)}>
            {t("voiceTranscript.tryAgain")}
          </button>
        </div>
      </div>
    );
  }

  if (entry.transcriptHidden) return null;

  const copyLabel = copyState === "copied" ? t("voiceTranscript.copied") : copyState === "failed" ? t("voiceTranscript.copyFailed") : t("voiceTranscript.copy");

  return (
    <div className="voice-transcript">
      <p className="voice-transcript-text">
        <MessageText text={transcript.text} emoji={false} />
      </p>
      <div className="voice-transcript-foot">
        <span>{t("voiceTranscript.transcribed")}</span>
        <span className="voice-transcript-actions">
          <button
            type="button"
            className="voice-transcript-link"
            onClick={() => {
              if (!navigator.clipboard?.writeText) {
                setCopyState("failed");
                return;
              }
              void navigator.clipboard
                .writeText(transcript.text)
                .then(() => setCopyState("copied"))
                .catch(() => setCopyState("failed"));
            }}
          >
            {copyLabel}
          </button>
          <button type="button" className="voice-transcript-link" onClick={() => store.hideTranscript(message)}>
            {t("voiceTranscript.hide")}
          </button>
        </span>
      </div>
    </div>
  );
}
