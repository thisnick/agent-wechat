import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { useMutation, type QueryClient } from "@tanstack/react-query";
import { MAX_CONTACT_DESCRIPTION_BYTES, type ContactPrivacySnapshot } from "./contact-privacy.ts";
import { operationAwaitsContactSync, type ContactEditRunner, type EditChange, type EditField } from "./contact-edit-runner.ts";

const utf8Encoder = new TextEncoder();

/** Normalize CRLF and outer whitespace identically to the daemon's description writer. */
export function normalizeContactDescription(value: string): string | null {
  const normalized = value.replace(/\r\n/g, "\n").trim();
  return normalized.length > 0 ? normalized : null;
}

/** UTF-8 byte length of a normalized contact description. */
export function contactDescriptionBytes(value: string): number {
  const normalized = normalizeContactDescription(value);
  return normalized ? utf8Encoder.encode(normalized).length : 0;
}

/** Whether a description contains control characters other than newline or tab. */
export function contactDescriptionHasInvalidChars(value: string): boolean {
  const normalized = normalizeContactDescription(value);
  if (!normalized) return false;
  for (const ch of normalized) {
    const code = ch.codePointAt(0) ?? 0;
    if (ch === "\n" || ch === "\t") continue;
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

/** Whether a description edit can be skipped because the server snapshot already matches and no sync is pending. */
export function shouldSkipDescriptionEdit(
  snapshot: Pick<ContactPrivacySnapshot, "description" | "remarkPending">,
  description: string | null,
  confirm: { value: string | null; awaitSync?: boolean } | null,
): boolean {
  if (snapshot.remarkPending) return false;
  if (confirm?.awaitSync && confirm.value !== description) return false;
  return (snapshot.description ?? null) === description;
}

/**
 * Private description state and mutation sharing the contact card's serialized
 * mutation scope and receipt runner.
 */
export function useContactDescriptionEditor({
  queryClient,
  scope,
  id,
  saved,
  fallbackDescription,
  dataReads,
  getDataReads,
  runner,
  failed,
  onClearPollBase,
  setFlashDone,
  uncertain,
  fieldError,
  onClearError,
}: {
  queryClient: QueryClient;
  scope: { id: string };
  id: string;
  saved: ContactPrivacySnapshot | undefined;
  fallbackDescription: string | null | undefined;
  dataReads: number;
  getDataReads: () => number;
  runner: ContactEditRunner;
  failed: (field: EditField, error: unknown) => void;
  onClearPollBase: () => void;
  setFlashDone: Dispatch<SetStateAction<Record<EditField, boolean>>>;
  uncertain: EditChange | null;
  fieldError: { message: string; retry: boolean } | undefined;
  onClearError: () => void;
}) {
  const [confirm, setConfirm] = useState<{ value: string | null; after: number; awaitSync: boolean } | null>(null);
  const confirmRef = useRef<{ value: string | null; after: number; awaitSync: boolean } | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [flushNow, setFlushNow] = useState(false);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const submittedRef = useRef<{ active: boolean; value: string | null }>({ active: false, value: null });

  const confirmingAt = (data: ContactPrivacySnapshot | null | undefined, reads: number) =>
    !!confirm && (!data || reads <= confirm.after || data.remarkPending || (confirm.awaitSync && (data.description ?? null) !== confirm.value));

  const confirming = confirmingAt(saved, dataReads);

  useEffect(() => {
    if (confirm && !confirming) {
      confirmRef.current = null;
      setConfirm(null);
    }
  }, [confirm, confirming]);

  const mutation = useMutation(
    {
      scope,
      mutationFn: async (description: string | null) => {
        const operation = await runner.attempt((snapshot) =>
          shouldSkipDescriptionEdit(snapshot, description, confirmRef.current)
            ? null
            : { key: crypto.randomUUID(), action: "description", contactId: id, input: { description, expectedVersion: snapshot.version } },
        );
        if (!operation) return;
        onClearPollBase();
        const nextConfirm = { value: description, after: getDataReads(), awaitSync: operationAwaitsContactSync(operation) };
        confirmRef.current = nextConfirm;
        setConfirm(nextConfirm);
        runner.refresh();
      },
      onMutate: () => setFlashDone((done) => ({ ...done, description: false })),
      onSuccess: (_, description) => {
        if (submittedRef.current.active && submittedRef.current.value === description) {
          submittedRef.current = { active: false, value: null };
        }
        setDraft((current) =>
          current !== null && normalizeContactDescription(current) === description && document.activeElement !== inputRef.current ? null : current,
        );
      },
      onError: (error, description) => {
        if (submittedRef.current.active && submittedRef.current.value === description) {
          submittedRef.current = { active: false, value: null };
        }
        failed("description", error);
      },
    },
    queryClient,
  );

  const saving = mutation.isPending ? mutation.variables : undefined;
  const base =
    (uncertain?.action === "description" ? (uncertain.input.description ?? "") : undefined) ??
    (saving !== undefined ? (saving ?? "") : undefined) ??
    (confirming ? (confirm?.value ?? "") : undefined) ??
    (saved ? saved.description : fallbackDescription) ??
    "";
  const value = draft ?? base;
  const normalizedDraft = draft !== null ? normalizeContactDescription(draft) : null;
  const normalizedBase = normalizeContactDescription(base);
  const edited = draft !== null && normalizedDraft !== normalizedBase;
  const bytes = contactDescriptionBytes(value);
  const tooLong = bytes > MAX_CONTACT_DESCRIPTION_BYTES;
  const invalidChars = contactDescriptionHasInvalidChars(value);
  const canFlush = edited && !tooLong && !invalidChars && !fieldError;
  const queued = canFlush && !mutation.isPending;

  return {
    inputRef,
    mutation,
    draft,
    value,
    bytes,
    tooLong,
    invalidChars,
    edited,
    canFlush,
    queued,
    flushNow,
    confirming,
    confirmingAt,
    setDescription(next: string) {
      submittedRef.current = { active: false, value: null };
      setDraft(next);
      setFlushNow(false);
      if (fieldError?.retry) onClearError();
    },
    leaveDescription() {
      if (edited) setFlushNow(true);
      else if (draft !== null && saving === undefined) setDraft(null);
    },
    triggerFlush() {
      setFlushNow(true);
    },
    commitDraft() {
      if (draft === null || !canFlush) return;
      const normalized = normalizeContactDescription(draft);
      if (submittedRef.current.active && submittedRef.current.value === normalized) return;
      submittedRef.current = { active: true, value: normalized };
      onClearError();
      setFlushNow(false);
      mutation.mutate(normalized);
    },
    setSync(nextValue: string | null, after: number, awaitSync: boolean) {
      onClearPollBase();
      const nextConfirm = { value: nextValue, after, awaitSync };
      confirmRef.current = nextConfirm;
      setConfirm(nextConfirm);
    },
  };
}
