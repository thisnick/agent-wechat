import { NativeApiError, type NativeMessage } from "@agent-wechat/shared";
import { NATIVE_CATCH_UP_LIMIT, NATIVE_CATCH_UP_WINDOW_MS, NativeConsumerState } from "./native-consumer-state.ts";
import { nativeRecallInfo } from "./native-recall-state.ts";
import { initializeWeChatPairGuard, trackWeChatIdentity } from "./account-loop.ts";
import { resolveWeChatAccount, type WeChatMonitorOptions, type WeChatNativeConfig } from "./types.ts";
import {
  acceptNativeEvent,
  dispatchNativeMessage,
  nativeMayAnswer,
  projectNativeRead,
  startNativeReadPump,
  synchronizeNativeEvents,
  NativeInputInvalidated,
} from "./native-monitor.ts";
import { ensureNativeHost } from "./native-host.ts";
import { getWeChatRuntime } from "./runtime.ts";
import { nativeConfigurationKey } from "./native-secrets.ts";

function createAccountProcessor(
  opts: WeChatMonitorOptions,
  native: WeChatNativeConfig,
  host: Awaited<ReturnType<typeof ensureNativeHost>>,
  state: NativeConsumerState,
  warn: (line: string) => void,
  reportSkipped: () => void,
  flushRead: () => Promise<void>,
  ready: () => boolean,
) {
  const core = getWeChatRuntime();
  const readFailures = new Map<string, number>();
  const configurationKey = nativeConfigurationKey(native);
  function currentAccount(cfg: ReturnType<typeof core.config.current>) {
    const account = resolveWeChatAccount(cfg, opts.account.accountId);
    if (!account?.enabled || !account.native || nativeConfigurationKey(account.native) !== configurationKey)
      throw new Error("Native service configuration changed; restart required before processing");
    return account;
  }
  const checkAccount = () => {
    try {
      currentAccount(core.config.current());
    } catch {
      throw new NativeInputInvalidated();
    }
  };
  const process = async () => {
    const cfg = core.config.current();
    const account = currentAccount(cfg);
    // Login can finish without closing the event stream. Learn our identity before the first turn.
    const beforeDispatch = account.named ? await host.client.account(native.accountId) : undefined;
    if (opts.abortSignal.aborted) return;
    if (beforeDispatch) trackWeChatIdentity(host.client, native.accountId, beforeDispatch.ownUsername);
    for (const item of state.items().filter((value) => value.state === "received")) {
      // A recall, a replacement or the catch-up limit may have settled it since this pass began.
      if (state.get(item.id)?.revision !== item.revision || state.get(item.id)?.state !== "received") continue;
      // Queued work holds only the message's identity; read the message as it is now.
      let message: NativeMessage;
      try {
        message = await host.client.message(native.accountId, item.id);
      } catch (error) {
        // An unreachable daemon ends the pass; the message stays queued for the next one.
        if (
          !(error instanceof NativeApiError) &&
          (error instanceof TypeError || (error as Error)?.name === "TimeoutError" || (error as Error)?.name === "AbortError")
        )
          throw error;
        // One message the daemon cannot return must not hold up the rest of the queue.
        const failures = (readFailures.get(item.id) ?? 0) + 1;
        readFailures.set(item.id, failures);
        if (error instanceof NativeApiError && error.status !== 404 && error.retryable && failures < 3) continue;
        readFailures.delete(item.id);
        state.finish(item.id, item.revision);
        if (!(error instanceof NativeApiError && error.status === 404))
          warn(`WeChat message ${item.id} could not be read from the daemon and was not answered`);
        continue;
      }
      readFailures.delete(item.id);
      if (state.get(item.id)?.revision !== item.revision) continue;
      if (message.accountId !== native.accountId || message.threadId !== item.threadId || (message.serverId ?? null) !== item.serverId) {
        state.finish(item.id, item.revision);
        warn(`WeChat message ${item.id} changed before it was handled and was not answered`);
        continue;
      }
      // Work queued before a long stop follows the same 24-hour rule as messages caught up.
      if (message.createdAt && Date.parse(message.createdAt) < Date.now() - NATIVE_CATCH_UP_WINDOW_MS) {
        if (state.finish(item.id, item.revision)) state.skipped.old++;
        continue;
      }
      const outcome = await dispatchNativeMessage({
        client: host.client,
        state,
        account,
        message,
        cfg,
        core,
        revision: item.revision,
        signal: opts.abortSignal,
        checkAccount,
        onDelivered: () => opts.setStatus({ accountId: account.accountId, lastOutboundAt: Date.now() }),
      });
      // Never retried: resending could reply twice. Logged once, not kept as a status warning.
      if (outcome === "needs_review") warn(`WeChat message ${item.id} was not retried: its model dispatch or reply could not be confirmed`);
    }
    reportSkipped();
    try {
      await flushRead();
    } catch {
      opts.log?.error?.("Native read projection is pending; thread read receipt retained for retry");
    }
    const handoffUnconfirmed = native.readPolicy === "on_model_dispatch" && state.items().some((value) => value.handoffUnconfirmed);
    const accountStatus = beforeDispatch ?? (await host.client.account(native.accountId));
    opts.setStatus({
      accountId: account.accountId,
      name: account.name,
      running: true,
      connected: ready(),
      linked: accountStatus.authenticated === true && accountStatus.connection === "online",
      handoffUnconfirmed,
    });
  };
  return { currentAccount, process };
}

export async function startNativeMonitor(opts: WeChatMonitorOptions): Promise<void> {
  const native = opts.account.native;
  if (!native) throw new Error("Native configuration is missing");
  const host = await ensureNativeHost(native);
  if (opts.account.named) await initializeWeChatPairGuard(host.client);
  const status = await host.client.status();
  if (typeof status.serverId !== "string") throw new Error("Native daemon identity is missing");
  const state = new NativeConsumerState(native.consumerStateDir, status.serverId, native.accountId);
  const core = getWeChatRuntime();
  const warn = (line: string) => {
    if (opts.log?.warn) opts.log.warn(line);
    else opts.log?.error?.(line);
  };
  if (state.heldOnOpen.length)
    warn(`${state.heldOnOpen.length} WeChat message(s) were not retried after restart: their model dispatch or reply could not be confirmed`);
  const reportSkipped = () => {
    const { old, limit, full } = state.skipped;
    state.skipped = { old: 0, limit: 0, full: 0 };
    if (old) opts.log?.info?.(`Skipped ${old} WeChat message(s) that arrived more than 24 hours ago`);
    if (limit) opts.log?.info?.(`Skipped ${limit} older missed WeChat message(s): catching up answers at most the newest ${NATIVE_CATCH_UP_LIMIT}`);
    if (full) warn(`${full} WeChat message(s) were not queued because the input queue is full`);
  };
  let backoff = 250;
  let readTask: Promise<void> | undefined;

  // Only messages the bot would answer are queued, live and while catching up.
  const answerable = (message: NativeMessage) => {
    const cfg = core.config.current();
    const account = currentAccount(cfg);
    return nativeMayAnswer(message, { account, cfg, core });
  };
  let startup = true;
  const flushRead = () => {
    if (native.readPolicy === "never") return Promise.resolve();
    return (readTask ??= projectNativeRead(host.client, native.accountId, state).finally(() => {
      readTask = undefined;
    }));
  };
  const { currentAccount, process } = createAccountProcessor(opts, native, host, state, warn, reportSkipped, flushRead, () => intakeReady);
  let processing: Promise<void> | undefined;
  let processAgain = false;
  let intakeReady = false;
  const scheduleProcess = () => {
    processAgain = true;
    if (processing || opts.abortSignal.aborted || !intakeReady) return;
    processing = (async () => {
      // Catching up holds back new passes, so work is not started before the catch-up limit applies.
      do {
        processAgain = false;
        await process();
      } while (processAgain && intakeReady && !opts.abortSignal.aborted);
    })()
      .catch(() => opts.log?.error?.("Native input processing was interrupted; durable custody was retained"))
      .finally(() => {
        processing = undefined;
      });
  };
  // Retry durable whole-thread reads while an otherwise quiet SSE stream
  // remains open, including late confirmations from the explicit model policy.
  const stopReadPump = startNativeReadPump(
    async () => {
      await flushRead();
      scheduleProcess();
      if (!opts.abortSignal.aborted)
        opts.setStatus({
          accountId: opts.account.accountId,
          handoffUnconfirmed: native.readPolicy === "on_model_dispatch" && state.items().some((value) => value.handoffUnconfirmed),
        });
    },
    () => opts.log?.error?.("Native read projection remains pending; thread read receipts retained"),
  );
  try {
    while (!opts.abortSignal.aborted) {
      try {
        // A prior ACK failure must not leave durable received items idle while an
        // otherwise quiet SSE connection waits for another message.
        if (state.cursor !== "0") {
          state.commit();
          await host.client.ack(native.accountId, "openclaw", state.cursor);
        }
        // Drain durable events before resuming stored input, then keep intake
        // independent of slow media/model work so a recall can invalidate it.
        intakeReady = false;
        await synchronizeNativeEvents(host.client, native.accountId, state, {
          answerable,
          includeQueued: startup,
          onResume: (from, to) =>
            warn(`WeChat event position ${from === "0" ? "was new" : `${from} had expired`}; resumed at ${to}, the start of the last 24 hours`),
        });
        if (opts.account.named) trackWeChatIdentity(host.client, native.accountId, (await host.client.account(native.accountId)).ownUsername);
        startup = false;
        reportSkipped();
        intakeReady = true;
        scheduleProcess();
        for await (const event of host.client.watch(native.accountId, state.cursor, opts.abortSignal)) {
          const message = await acceptNativeEvent(host.client, native.accountId, state, event, { answerable });
          reportSkipped();
          if (message?.direction === "incoming" && event.data.origin === "live" && !nativeRecallInfo(message))
            opts.setStatus({ accountId: opts.account.accountId, lastInboundAt: Date.now() });
          state.commit();
          await host.client.ack(native.accountId, "openclaw", state.cursor);
          scheduleProcess();
          backoff = 250;
        }
        if (!opts.abortSignal.aborted) throw new Error("Native event stream closed");
      } catch (error) {
        if (opts.abortSignal.aborted) break;
        intakeReady = false;
        // An expired cursor is resumed from the catch-up window on the next pass.
        opts.setStatus({ accountId: opts.account.accountId, connected: false, running: true });
        opts.log?.error?.("Native event stream interrupted; retained cursor/custody will resume without replaying sends");
        await new Promise<void>((resolve) => {
          const finish = () => {
            clearTimeout(timer);
            opts.abortSignal.removeEventListener("abort", finish);
            resolve();
          };
          const timer = setTimeout(finish, backoff);
          opts.abortSignal.addEventListener("abort", finish, { once: true });
        });
        backoff = Math.min(backoff * 2, 30000);
      }
    }
  } finally {
    stopReadPump();
    if (opts.account.named) trackWeChatIdentity(host.client, native.accountId);
  }
  opts.setStatus({ accountId: opts.account.accountId, running: false, connected: false });
}
