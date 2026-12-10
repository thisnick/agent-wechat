import { useEffect, useState, type Dispatch, type SetStateAction } from "react";
import { useMutation, type QueryClient } from "@tanstack/react-query";
import type { ContactPrivacySnapshot } from "./contact-privacy.ts";
import { sameLabelIds } from "./contact-label-helpers.ts";
import { operationAwaitsContactSync, type ContactEditRunner, type EditField } from "./contact-edit-runner.ts";

type SyncTarget<T> = { value: T; after: number } | null;

/**
 * Contact star, block, and label mutations sharing the contact card's mutation
 * scope and receipt runner. Tracks async sync confirmation for WeCom star/block
 * (CGI 806 -> CGI 810) and ordinary contact labels (CGI 638 -> ModContact sync).
 */
export function useContactMarksAndLabels({
  queryClient,
  scope,
  id,
  saved,
  dataReads,
  runner,
  failed,
  onStart,
  onClearPollBase,
  setFlashDone,
}: {
  queryClient: QueryClient;
  scope: { id: string };
  id: string;
  saved: ContactPrivacySnapshot | undefined;
  dataReads: number;
  runner: ContactEditRunner;
  failed: (field: EditField, error: unknown) => void;
  onStart: (field: EditField) => void;
  onClearPollBase: () => void;
  setFlashDone: Dispatch<SetStateAction<Record<EditField, boolean>>>;
}) {
  const [starConfirm, setStarConfirm] = useState<SyncTarget<boolean>>(null);
  const [blockConfirm, setBlockConfirm] = useState<SyncTarget<boolean>>(null);
  const [labelsConfirm, setLabelsConfirm] = useState<SyncTarget<number[]>>(null);

  const starConfirmingAt = (data: ContactPrivacySnapshot | null | undefined, reads: number) =>
    !!starConfirm && (!data || reads <= starConfirm.after || data.starred !== starConfirm.value);
  const blockConfirmingAt = (data: ContactPrivacySnapshot | null | undefined, reads: number) =>
    !!blockConfirm && (!data || reads <= blockConfirm.after || data.blocked !== blockConfirm.value);
  const labelsConfirmingAt = (data: ContactPrivacySnapshot | null | undefined, reads: number) =>
    !!labelsConfirm &&
    (!data ||
      reads <= labelsConfirm.after ||
      !sameLabelIds(
        data.labels.map((item) => item.id),
        labelsConfirm.value,
      ));

  const starConfirming = starConfirmingAt(saved, dataReads);
  const blockConfirming = blockConfirmingAt(saved, dataReads);
  const labelsConfirming = labelsConfirmingAt(saved, dataReads);

  useEffect(() => {
    if (starConfirm && !starConfirming) setStarConfirm(null);
  }, [starConfirm, starConfirming]);
  useEffect(() => {
    if (blockConfirm && !blockConfirming) setBlockConfirm(null);
  }, [blockConfirm, blockConfirming]);
  useEffect(() => {
    if (labelsConfirm && !labelsConfirming) setLabelsConfirm(null);
  }, [labelsConfirm, labelsConfirming]);

  const starMutation = useMutation(
    {
      scope,
      mutationFn: async (starred: boolean) => {
        const operation = await runner.attempt((snapshot) =>
          snapshot.starred === starred
            ? null
            : { key: crypto.randomUUID(), action: "star", contactId: id, input: { starred, expectedVersion: snapshot.version } },
        );
        if (!operation) return;
        const fresh = await runner.readFresh().catch(() => undefined);
        if (operationAwaitsContactSync(operation) && fresh?.starred !== starred) {
          onClearPollBase();
          setStarConfirm({ value: starred, after: dataReads });
          runner.refresh();
        }
      },
      onMutate: () => {
        onStart("star");
        setFlashDone((done) => ({ ...done, star: false }));
      },
      onError: (error) => failed("star", error),
    },
    queryClient,
  );

  const blockMutation = useMutation(
    {
      scope,
      mutationFn: async (blocked: boolean) => {
        const operation = await runner.attempt((snapshot) =>
          snapshot.blocked === blocked
            ? null
            : { key: crypto.randomUUID(), action: "block", contactId: id, input: { blocked, expectedVersion: snapshot.version } },
        );
        if (!operation) return;
        const fresh = await runner.readFresh().catch(() => undefined);
        if (operationAwaitsContactSync(operation) && fresh?.blocked !== blocked) {
          onClearPollBase();
          setBlockConfirm({ value: blocked, after: dataReads });
          runner.refresh();
        }
      },
      onMutate: () => {
        onStart("block");
        setFlashDone((done) => ({ ...done, block: false }));
      },
      onError: (error) => failed("block", error),
    },
    queryClient,
  );

  const labelsMutation = useMutation(
    {
      scope,
      mutationFn: async (labelIds: number[]) => {
        const operation = await runner.attempt((snapshot) =>
          sameLabelIds(
            snapshot.labels.map((item) => item.id),
            labelIds,
          )
            ? null
            : { key: crypto.randomUUID(), action: "labels", contactId: id, input: { labelIds, expectedVersion: snapshot.version } },
        );
        if (!operation) return;
        const fresh = await runner.readFresh().catch(() => undefined);
        if (
          operationAwaitsContactSync(operation) &&
          (!fresh ||
            !sameLabelIds(
              fresh.labels.map((item) => item.id),
              labelIds,
            ))
        ) {
          onClearPollBase();
          setLabelsConfirm({ value: labelIds, after: dataReads });
          runner.refresh();
        }
      },
      onMutate: () => {
        onStart("labels");
        setFlashDone((done) => ({ ...done, labels: false }));
      },
      onError: (error) => failed("labels", error),
    },
    queryClient,
  );

  return {
    starMutation,
    blockMutation,
    labelsMutation,
    starConfirming,
    blockConfirming,
    labelsConfirming,
    starConfirm,
    blockConfirm,
    labelsConfirm,
    confirmingAt: (data: ContactPrivacySnapshot | null | undefined, reads: number) =>
      starConfirmingAt(data, reads) || blockConfirmingAt(data, reads) || labelsConfirmingAt(data, reads),
    setStarSync(value: boolean, after: number) {
      onClearPollBase();
      setStarConfirm({ value, after });
    },
    setBlockSync(value: boolean, after: number) {
      onClearPollBase();
      setBlockConfirm({ value, after });
    },
    setLabelsSync(value: number[], after: number) {
      onClearPollBase();
      setLabelsConfirm({ value, after });
    },
  };
}
