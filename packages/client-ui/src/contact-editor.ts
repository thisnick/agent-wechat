import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { NativeApiError, type NativeContactLabelRef, type NativeOperation } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";
import {
  contactChangeActions,
  defaultContactPrivacy,
  readContactPrivacyWithPendingRetry,
  sameContactPrivacy,
  DESCRIPTION_AUTOSAVE_MS,
  MAX_CONTACT_REMARK_BYTES,
  PRIVACY_AUTOSAVE_MS,
  REMARK_AUTOSAVE_MS,
  REMARK_POLL_LIMIT,
  REMARK_POLL_MS,
  SAVED_FLASH_MS,
  type ContactDetailActions,
  type ContactPrivacy,
  type ContactPrivacySnapshot,
} from "./contact-privacy.ts";
import { contactKey, type ContactSnapshot } from "./contact-queries.ts";
import {
  createContactEditRunner,
  EditBlocked,
  EditFailed,
  EditUncertain,
  editReceipts,
  interrupted,
  operationAwaitsContactSync,
  rejected,
  unsettled,
  type EditChange,
  type EditField,
  type SaveState,
} from "./contact-edit-runner.ts";
import { useContactDescriptionEditor } from "./contact-description-editor.ts";
import { useContactMarksAndLabels } from "./contact-marks-editor.ts";

export { EditBlocked, editReceipts, unsettled, type EditField, type SaveState };

/** Whether a remark edit can be skipped because the server snapshot already has it and no sync is pending. */
export function shouldSkipRemarkEdit(
  snapshot: Pick<ContactPrivacySnapshot, "remark" | "remarkPending">,
  remark: string | null,
  confirm: { value: string | null; awaitSync?: boolean } | null,
): boolean {
  if (snapshot.remarkPending) return false;
  if (confirm?.awaitSync && confirm.value !== remark) return false;
  return (snapshot.remark ?? null) === remark;
}

const ALL_FIELDS: readonly EditField[] = ["privacy", "remark", "description", "labels", "star", "block"];
const INITIAL_FLASH: Record<EditField, boolean> = { privacy: true, remark: true, description: true, labels: true, star: true, block: true };

/**
 * A friend's remark, private description, relationship privacy, star, block, and labels
 * on the contact card. All edits share one mutation scope and receipt slot so each reads
 * the contact's current version when it starts. Works for both ordinary friends and WeCom contacts.
 */
export function useContactEditor({
  connection,
  account,
  friendId,
  actions,
  paused,
  fallbackRemark,
  fallbackDescription,
  fallbackRemarkImageRevision,
  fallbackStarred,
  fallbackBlocked,
  fallbackLabels,
  changed,
}: {
  connection: Connection;
  account: string;
  friendId: string | null;
  actions: ContactDetailActions;
  /** True while a contact refresh owns the contact; reads and saves wait. */
  paused: boolean;
  /** Catalog fallbacks shown until the contact snapshot has been read. */
  fallbackRemark: string | null | undefined;
  fallbackDescription?: string | null;
  fallbackRemarkImageRevision?: string | null;
  fallbackStarred?: boolean;
  fallbackBlocked?: boolean;
  fallbackLabels?: NativeContactLabelRef[];
  changed: () => void;
}) {
  const queries = connection.session.contactQueries;
  const queryClient = queries.client;
  const client = connection.session.client;
  const id = friendId ?? "";
  const key = contactKey(account, id);
  const receipts = editReceipts(connection.cache, account, id);
  const denied = useSyncExternalStore(queries.subscribe, () => queries.denied(account));
  const [waiting, setWaiting] = useState(false);
  const read = (signal: AbortSignal) =>
    readContactPrivacyWithPendingRetry<ContactSnapshot>((s) => queries.read(account, id, s), signal, {
      pending: () => setWaiting(true),
    }).finally(() => setWaiting(false));

  const runner = createContactEditRunner({ connection, account, friendId, actions, read, changed });

  const [confirm, setConfirm] = useState<{ value: string | null; after: number; awaitSync: boolean } | null>(null);
  const pollBase = useRef<number | null>(null);
  const reads = () => {
    const state = queryClient.getQueryState(key);
    return { data: state?.dataUpdateCount ?? 0, all: (state?.dataUpdateCount ?? 0) + (state?.errorUpdateCount ?? 0) };
  };
  const confirmingRemarkAt = (data: ContactSnapshot | undefined, dataReads: number) =>
    !!confirm && (!data || dataReads <= confirm.after || data.remarkPending || (confirm.awaitSync && (data.remark ?? null) !== confirm.value));

  const [uncertain, setUncertain] = useState<EditChange | null>(() => (friendId ? receipts.restore() : null));
  const [checking, setChecking] = useState(false);
  const [retryOriginal, setRetryOriginal] = useState(false);
  const [permissionDenied, setPermissionDenied] = useState(false);
  const [fieldError, setFieldError] = useState<{ field: EditField; message: string; retry: boolean } | null>(null);
  const [flashDone, setFlashDone] = useState<Record<EditField, boolean>>(INITIAL_FLASH);
  const [recovered, setRecovered] = useState<EditField | null>(null);

  const scope = { id: `contact-edit:${account}:${id}` };
  const marksConfirmingRef = useRef<(data: ContactPrivacySnapshot | null | undefined, r: number) => boolean>(() => false);
  const descriptionConfirmingRef = useRef<(data: ContactPrivacySnapshot | null | undefined, r: number) => boolean>(() => false);

  const query = useQuery(
    {
      queryKey: key,
      queryFn: ({ signal }) => read(signal),
      enabled: !!friendId && !denied && !paused,
      refetchInterval: (current) => {
        const data = current.state.data;
        const done = current.state.dataUpdateCount + current.state.errorUpdateCount;
        const needsPoll =
          data?.remarkPending ||
          confirmingRemarkAt(data, current.state.dataUpdateCount) ||
          descriptionConfirmingRef.current(data, current.state.dataUpdateCount) ||
          marksConfirmingRef.current(data, current.state.dataUpdateCount);
        if (!needsPoll) {
          pollBase.current = null;
          return false;
        }
        pollBase.current ??= done;
        return done - pollBase.current < REMARK_POLL_LIMIT ? REMARK_POLL_MS : false;
      },
    },
    queryClient,
  );

  const saved: ContactPrivacySnapshot | undefined = query.data ?? undefined;
  const readError = denied
    ? t("contactsUi.privacyReadPermission")
    : query.error && !(query.error instanceof DOMException && query.error.name === "AbortError")
      ? t(query.error instanceof NativeApiError && query.error.status === 403 ? "contactsUi.privacyReadPermission" : "contactsUi.privacyReadFailed")
      : "";
  const currentReads = reads();
  const remarkConfirming = confirmingRemarkAt(saved, currentReads.data);
  const pollExpired = pollBase.current !== null && currentReads.all - pollBase.current >= REMARK_POLL_LIMIT;

  useEffect(() => {
    if (confirm && !remarkConfirming) setConfirm(null);
  }, [confirm, remarkConfirming]);

  function failed(field: EditField, error: unknown) {
    if (error instanceof EditUncertain) {
      setUncertain(error.change);
      return;
    }
    if (error instanceof EditBlocked || interrupted(error)) return;
    const permission = error instanceof NativeApiError && error.status === 403;
    if (permission) setPermissionDenied(true);
    setFieldError({
      field,
      message: permission
        ? field === "remark"
          ? t("contactsUi.remarkPermission")
          : field === "description"
            ? t("contactsUi.descriptionPermission")
            : field === "privacy"
              ? t("contactsUi.privacyPermission")
              : readableError(error)
        : error instanceof EditFailed
          ? t("contactsUi.saveFailedDetail")
          : readableError(error),
      retry: !permission && (field === "privacy" || field === "remark" || field === "description"),
    });
    runner.refresh();
  }

  const description = useContactDescriptionEditor({
    queryClient,
    scope,
    id,
    saved,
    fallbackDescription,
    dataReads: currentReads.data,
    getDataReads: () => reads().data,
    runner,
    failed,
    onClearPollBase: () => {
      pollBase.current = null;
    },
    setFlashDone,
    uncertain,
    fieldError,
    onClearRetryError: () => setFieldError(null),
  });
  descriptionConfirmingRef.current = description.confirmingAt;

  const marks = useContactMarksAndLabels({
    queryClient,
    scope,
    id,
    saved,
    dataReads: currentReads.data,
    runner,
    failed,
    onStart: () => setFieldError(null),
    onClearPollBase: () => {
      pollBase.current = null;
    },
    setFlashDone,
  });
  marksConfirmingRef.current = marks.confirmingAt;

  const privacyMutation = useMutation(
    {
      scope,
      mutationFn: async (edits: Partial<ContactPrivacy>) => {
        const operation = await runner.attempt((snapshot) => {
          if (!snapshot.privacy) return null;
          const privacy = { ...snapshot.privacy, ...edits };
          return sameContactPrivacy(privacy, snapshot.privacy)
            ? null
            : { key: crypto.randomUUID(), action: "privacy", contactId: id, input: { privacy, expectedVersion: snapshot.version } };
        });
        if (operation) await runner.readFresh().catch(() => undefined);
      },
      onMutate: () => setFlashDone((done) => ({ ...done, privacy: false })),
      onError: (error, edits) => {
        failed("privacy", error);
        if (!(error instanceof EditUncertain)) setPrivacyEdits((local) => ({ ...edits, ...local }));
      },
    },
    queryClient,
  );

  const remarkMutation = useMutation(
    {
      scope,
      mutationFn: async (remark: string | null) => {
        const operation = await runner.attempt((snapshot) =>
          shouldSkipRemarkEdit(snapshot, remark, confirm)
            ? null
            : { key: crypto.randomUUID(), action: "remark", contactId: id, input: { remark, expectedVersion: snapshot.version } },
        );
        if (!operation) return;
        pollBase.current = null;
        setConfirm({ value: remark, after: reads().data, awaitSync: operationAwaitsContactSync(operation) });
        runner.refresh();
      },
      onMutate: () => setFlashDone((done) => ({ ...done, remark: false })),
      onSuccess: (_, remark) => {
        setRemarkDraft((draft) => (draft !== null && (draft.trim() || null) === remark && document.activeElement !== remarkInput.current ? null : draft));
      },
      onError: (error) => failed("remark", error),
    },
    queryClient,
  );

  async function recover(resend: boolean) {
    const change = uncertain;
    if (!change || checking) return;
    setChecking(true);
    setFieldError(null);
    setRetryOriginal(false);
    setRecovered(null);
    try {
      let operation: NativeOperation;
      if (resend) {
        operation = await runner.submitEdit(change);
      } else if (!change.operation) {
        setRetryOriginal(true);
        return;
      } else {
        operation = await client.operation(account, change.operation.id);
        if (
          operation.accountId !== account ||
          operation.kind !== "contact_mutation" ||
          (operation.result as { action?: unknown } | null)?.action !== contactChangeActions[change.action] ||
          (change.operation && operation.id !== change.operation.id)
        )
          throw Error(t("contactsUi.operationMismatch"));
        operation = await runner.settle(change, operation);
      }
      if (change.action === "remark") {
        pollBase.current = null;
        setConfirm({ value: change.input.remark, after: reads().data, awaitSync: operationAwaitsContactSync(operation) });
        runner.refresh();
      } else if (change.action === "description") {
        description.setSync(change.input.description, reads().data, operationAwaitsContactSync(operation));
        runner.refresh();
      } else {
        await runner.readFresh().catch(() => undefined);
        if (operationAwaitsContactSync(operation)) {
          if (change.action === "star") marks.setStarSync(change.input.starred, reads().data);
          else if (change.action === "block") marks.setBlockSync(change.input.blocked, reads().data);
          else if (change.action === "labels") marks.setLabelsSync(change.input.labelIds, reads().data);
        }
      }
      setUncertain(null);
      setFlashDone((done) => ({ ...done, [change.action]: false }));
      setRecovered(change.action);
    } catch (error) {
      if (error instanceof EditUncertain) setUncertain(error.change);
      else if (error instanceof EditFailed || (rejected(error) && resend)) {
        setUncertain(null);
        failed(change.action, error);
      } else {
        if (!change.operation && !resend && error instanceof NativeApiError && error.status === 404) setRetryOriginal(true);
        setFieldError({ field: change.action, message: readableError(error), retry: false });
      }
    } finally {
      setChecking(false);
    }
  }

  useEffect(() => {
    if (!uncertain?.operation || !["queued", "running"].includes(uncertain.operation.state) || checking) return;
    const timer = setTimeout(() => void recover(false), 800);
    return () => clearTimeout(timer);
  }, [uncertain, checking]);

  const [privacyEdits, setPrivacyEdits] = useState<Partial<ContactPrivacy>>({});
  const savingPrivacy = privacyMutation.isPending ? privacyMutation.variables : undefined;
  const privacyBase: ContactPrivacy = {
    ...(saved?.privacy ?? defaultContactPrivacy()),
    ...(uncertain?.action === "privacy" ? uncertain.input.privacy : {}),
    ...savingPrivacy,
  };
  const privacy = { ...privacyBase, ...privacyEdits };
  const privacyEdited = !sameContactPrivacy(privacy, privacyBase);
  useEffect(() => {
    setPrivacyEdits((edits) => {
      const kept = Object.fromEntries(Object.entries(edits).filter(([field, value]) => privacyBase[field as keyof ContactPrivacy] !== value));
      return Object.keys(kept).length === Object.keys(edits).length ? edits : kept;
    });
  }, [privacyBase.chatsOnly, privacyBase.hideMyPosts, privacyBase.hideTheirPosts]);

  const [remarkDraft, setRemarkDraft] = useState<string | null>(null);
  const [remarkFlush, setRemarkFlush] = useState(false);
  const remarkInput = useRef<HTMLInputElement>(null);
  const savingRemark = remarkMutation.isPending ? remarkMutation.variables : undefined;
  const remarkBase =
    (uncertain?.action === "remark" ? (uncertain.input.remark ?? "") : undefined) ??
    (savingRemark !== undefined ? (savingRemark ?? "") : undefined) ??
    (remarkConfirming ? (confirm?.value ?? "") : undefined) ??
    (saved ? saved.remark : fallbackRemark) ??
    "";
  const remarkValue = remarkDraft ?? remarkBase;
  const remarkEdited = remarkDraft !== null && remarkDraft.trim() !== remarkBase;
  const remarkTooLong = new TextEncoder().encode(remarkValue.trim()).length > MAX_CONTACT_REMARK_BYTES;

  const ready = !!friendId && !!saved && !query.isFetching && !uncertain && !checking && !permissionDenied && !readError && !paused;
  const privacyQueued = !!saved?.privacy && privacyEdited && !privacyMutation.isPending && fieldError?.field !== "privacy";
  const remarkQueued = remarkEdited && !remarkTooLong && !remarkMutation.isPending && fieldError?.field !== "remark";
  const descriptionQueued = description.queued;
  const descriptionDraft = description.draft;
  const descriptionFlush = description.flushNow;
  const commitDescriptionRef = useRef(description.commitDraft);
  commitDescriptionRef.current = description.commitDraft;
  useEffect(() => {
    if (!ready || (!privacyQueued && !remarkQueued && !descriptionQueued)) return;
    const delay = privacyQueued ? PRIVACY_AUTOSAVE_MS : remarkQueued ? (remarkFlush ? 0 : REMARK_AUTOSAVE_MS) : descriptionFlush ? 0 : DESCRIPTION_AUTOSAVE_MS;
    const timer = setTimeout(() => {
      setFieldError(null);
      if (privacyQueued) {
        setPrivacyEdits({});
        privacyMutation.mutate(privacyEdits);
      } else if (remarkQueued && remarkDraft !== null) {
        setRemarkFlush(false);
        remarkMutation.mutate(remarkDraft.trim() || null);
      } else if (descriptionQueued && descriptionDraft !== null) {
        commitDescriptionRef.current();
      }
    }, delay);
    return () => clearTimeout(timer);
  }, [ready, privacyQueued, remarkQueued, descriptionQueued, privacyEdits, remarkDraft, remarkFlush, descriptionDraft, descriptionFlush, saved]);

  function status(field: EditField): SaveState | null {
    if (uncertain?.action === field) return "uncertain";
    const mutation =
      field === "privacy"
        ? privacyMutation
        : field === "remark"
          ? remarkMutation
          : field === "description"
            ? description.mutation
            : field === "labels"
              ? marks.labelsMutation
              : field === "star"
                ? marks.starMutation
                : marks.blockMutation;
    if (mutation.isPending) return "saving";
    if (fieldError?.field === field) return "failed";
    if (field === "remark" && remarkConfirming) return pollExpired ? "unsynced" : "syncing";
    if (field === "description" && description.confirming) return pollExpired ? "unsynced" : "syncing";
    if (field === "star" && marks.starConfirming) return pollExpired ? "unsynced" : "syncing";
    if (field === "block" && marks.blockConfirming) return pollExpired ? "unsynced" : "syncing";
    if (field === "labels" && marks.labelsConfirming) return pollExpired ? "unsynced" : "syncing";
    return (mutation.isSuccess || recovered === field) && !flashDone[field] ? "saved" : null;
  }

  const statuses = ALL_FIELDS.map(status);
  const statusesKey = statuses.join(",");
  useEffect(() => {
    const doneFields = ALL_FIELDS.filter((field) => status(field) === "saved");
    if (!doneFields.length) return;
    const timer = setTimeout(() => setFlashDone((done) => ({ ...done, ...Object.fromEntries(doneFields.map((field) => [field, true])) })), SAVED_FLASH_MS);
    return () => clearTimeout(timer);
  }, [statusesKey]);

  const starred =
    (uncertain?.action === "star" ? uncertain.input.starred : undefined) ??
    (marks.starMutation.isPending ? marks.starMutation.variables : undefined) ??
    (marks.starConfirming ? marks.starConfirm?.value : undefined) ??
    (saved ? saved.starred : fallbackStarred) ??
    false;

  const blocked =
    (uncertain?.action === "block" ? uncertain.input.blocked : undefined) ??
    (marks.blockMutation.isPending ? marks.blockMutation.variables : undefined) ??
    (marks.blockConfirming ? marks.blockConfirm?.value : undefined) ??
    (saved ? saved.blocked : fallbackBlocked) ??
    false;

  const labels = saved ? saved.labels : (fallbackLabels ?? []);
  const pendingLabelIds =
    (uncertain?.action === "labels" ? uncertain.input.labelIds : undefined) ??
    (marks.labelsMutation.isPending ? marks.labelsMutation.variables : undefined) ??
    (marks.labelsConfirming ? marks.labelsConfirm?.value : undefined);

  return {
    denied,
    snapshot: saved,
    loading: !!friendId && !denied && query.isPending && query.fetchStatus === "fetching",
    waiting,
    readError,
    permissionDenied,
    locked: permissionDenied || paused || !!readError || !!uncertain || checking || (!saved && !uncertain),
    privacy,
    privacyEdited,
    setPrivacy(value: ContactPrivacy) {
      const keys = Object.keys(value) as (keyof ContactPrivacy)[];
      setPrivacyEdits(Object.fromEntries(keys.filter((field) => value[field] !== privacyBase[field]).map((field) => [field, value[field]])));
      if (fieldError?.field === "privacy" && fieldError.retry) setFieldError(null);
    },
    remarkInput,
    remarkValue,
    remarkTooLong,
    remarkConfirming,
    acceptedRemark: remarkConfirming ? (confirm?.value ?? null) : undefined,
    setRemark(value: string) {
      setRemarkDraft(value);
      setRemarkFlush(false);
      if (fieldError?.field === "remark" && fieldError.retry) setFieldError(null);
    },
    leaveRemark() {
      if (remarkEdited) setRemarkFlush(true);
      else if (remarkDraft !== null && savingRemark === undefined) setRemarkDraft(null);
    },
    descriptionInput: description.inputRef,
    descriptionValue: description.value,
    descriptionBytes: description.bytes,
    descriptionTooLong: description.tooLong,
    descriptionInvalidChars: description.invalidChars,
    descriptionEdited: description.edited,
    setDescription: description.setDescription,
    leaveDescription: description.leaveDescription,
    remarkImageRevision: saved ? saved.remarkImageRevision : (fallbackRemarkImageRevision ?? null),
    remarkPending: saved?.remarkPending === true,
    dataReads: currentReads.data,
    getDataReads: () => reads().data,
    starred,
    setStarred(value: boolean) {
      if (!saved || uncertain || checking || permissionDenied || readError || paused) return;
      marks.starMutation.mutate(value);
    },
    blocked,
    setBlocked(value: boolean) {
      if (!saved || uncertain || checking || permissionDenied || readError || paused) return;
      marks.blockMutation.mutate(value);
    },
    labels,
    pendingLabelIds,
    setLabelIds(ids: number[]) {
      if (!saved || uncertain || checking || permissionDenied || readError || paused) return;
      marks.labelsMutation.mutate(ids);
    },
    flush() {
      if (!ready || privacyQueued) return;
      if (remarkQueued && remarkDraft !== null) remarkMutation.mutate(remarkDraft.trim() || null);
      if (descriptionQueued) description.commitDraft();
    },
    status,
    detail(field: EditField) {
      if (fieldError?.field === field) return fieldError.message;
      if (uncertain?.action === field) return t("contactsUi.saveUncertainDetail");
      return null;
    },
    retry(field: EditField) {
      return fieldError?.field === field && fieldError.retry ? () => setFieldError(null) : undefined;
    },
    check: () => void recover(false),
    retryOriginal: retryOriginal && uncertain ? () => void recover(true) : undefined,
    checking,
    refresh: runner.refresh,
  };
}
