import { useEffect, useRef, useState, type FormEvent } from "react";
import type { NativeOperation } from "@agent-wechat/shared";
import {
  bootstrap,
  connect,
  control,
  previewHubs,
  simulatorClock,
  type Connection,
  type PreviewHub,
} from "./connection.ts";
import { richText, t } from "./i18n.ts";
import {
  openWhenFree,
  waitForSignIn,
  type LoginStrategyChoice,
  type OpenedLogin,
} from "./login-attempt.ts";
import { pause, readableError } from "./session.ts";
import { ErrorNotice, Icon, Welcome } from "./ui.tsx";

export function ConnectionForm({
  onConnect,
  error: initialError,
  onBack,
  initialEndpoint,
}: {
  onConnect: (c: Connection) => void;
  error: string;
  onBack?: () => void;
  initialEndpoint?: string;
}) {
  const [endpoint, setEndpoint] = useState(initialEndpoint ?? location.origin),
    [token, setToken] = useState("");
  const [error, setError] = useState(initialError),
    [busy, setBusy] = useState(false),
    [show, setShow] = useState(false);
  const [hubs, setHubs] = useState<PreviewHub[]>([]);
  useEffect(() => {
    let cancelled = false;
    void previewHubs().then(value => { if (!cancelled) setHubs(value); }).catch(() => {});
    return () => { cancelled = true; };
  }, []);
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const remembered =
        import.meta.env.DEV && new URL(endpoint).origin === location.origin
          ? await bootstrap(token)
          : null;
      const connection = remembered ?? (await connect(endpoint, token));
      setToken("");
      onConnect(connection);
    } catch (e) {
      setError(readableError(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Welcome simulator={false}>
      {onBack && (
        <button
          className="step-back"
          type="button"
          disabled={busy}
          onClick={onBack}
        >
          <Icon name="back" /> {t("main.back")}
        </button>
      )}
      <div className="welcome-heading">
        <h1>
          {t("main.connectAgentWechatHub")}
        </h1>
        <p>
          {t("main.enterAddressAccessKeyAgent")}
        </p>
      </div>
      {hubs.length > 1 && <div className="preview-hubs" aria-label={t("main.previewHubs")}>
        {hubs.map(hub => <button key={hub.id} type="button" className="secondary" disabled={busy}
          onClick={() => {
            setBusy(true); setError("");
            void bootstrap(undefined, hub.id).then(value => {
              if (!value) throw Error(t("main.reopenPrivatePreviewLinkChoose"));
              onConnect(value);
            }).catch(e => setError(readableError(e))).finally(() => setBusy(false));
          }}>{hub.name}</button>)}
      </div>}
      <form onSubmit={submit}>
        <div className="remote-fields">
          <label htmlFor="hub-address">
            {t("main.agentWechatHubAddress")}
          </label>
          <div className="connection-input">
            <Icon name="server" />
            <input
              id="hub-address"
              type="url"
              required
              value={endpoint}
              onChange={(e) => setEndpoint(e.target.value)}
              autoComplete="off"
            />
          </div>
          <label htmlFor="hub-key">
            {t("main.agentWechatHubAccessKey")}
          </label>
          <div className="connection-input">
            <input
              id="hub-key"
              type={show ? "text" : "password"}
              required
              value={token}
              onChange={(e) => setToken(e.target.value)}
              autoComplete="off"
            />
            <button type="button" onClick={() => setShow(!show)}>
              {show ? t("main.hide") : t("main.show")}
            </button>
          </div>
        </div>
        {error && <ErrorNotice>{error}</ErrorNotice>}
        <button className="continue-button" disabled={busy}>
          {busy ? t("main.connecting") : t("main.connect")}{" "}
          <Icon name="chevron" />
        </button>
      </form>
      <details className="hub-help">
        <summary>
          {t("main.useDeviceAgentWechatHub")}
        </summary>
        <p>
          {richText("main.localDevHelp", { command: <code>pnpm client:dev</code> })}
        </p>
      </details>
    </Welcome>
  );
}

export function Login({
  connection,
  account,
  signedIn,
  cancel,
  start,
}: {
  connection: Connection;
  account: string;
  signedIn: () => Promise<void>;
  cancel: () => void;
  /**
   * True when the person chose to sign in (they opened this account's sign-in
   * page). False when a sign-out brought the screen up: then nothing is sent
   * until they choose to sign in, since a trusted computer can sign in without
   * the phone and they may have signed in somewhere else on purpose.
   */
  start: boolean;
}) {
  const [started, setStarted] = useState(start),
    // A sign-out brought the screen up and nothing is running: wait for a choice.
    [idle, setIdle] = useState(false),
    [operation, setOperation] = useState<NativeOperation | null>(null),
    [qr, setQr] = useState(""),
    [error, setError] = useState(""),
    [attempt, setAttempt] = useState(0),
    [strategy, setStrategy] = useState<LoginStrategyChoice>("auto"),
    // What the running attempt actually does: a resumed or repeated attempt
    // keeps its own strategy, and an `auto` attempt may or may not show a QR.
    [used, setUsed] = useState<LoginStrategyChoice>("auto"),
    [qrShown, setQrShown] = useState(false),
    // The hub said the account is busy; the attempt is retried shortly.
    [accountBusy, setAccountBusy] = useState(false),
    [clock, setClock] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const operationId = useRef<string | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    let url = "";
    const login = connection.loginAttempt(account);
    const accountSignedIn = async () =>
      (await connection.session.accounts()).some(
        (item) => item.id === account && item.authenticated === true,
      );
    void (async () => {
      try {
        setError("");
        setOperation(null);
        setQr("");
        setQrShown(false);
        setAccountBusy(false);
        setIdle(false);
        // Until the person chooses to sign in, only pick up an attempt that is
        // already running (for example, after a reload); never start one.
        const resumed = started ? null : await login.resume();
        if (!started && !resumed) {
          if (controller.signal.aborted) return;
          setIdle(true);
          // The account may be signed in elsewhere meanwhile; open the chats
          // then, rather than offering a sign-in it no longer needs.
          await waitForSignIn({
            signal: controller.signal,
            wait: pause,
            signedIn: accountSignedIn,
          });
          if (controller.signal.aborted) return;
          connection.clearLogout(account);
          await signedIn();
          return;
        }
        // A busy account (for example, still running the first sync after a
        // sign-in that just succeeded) refuses a new sign-in for a few seconds.
        // Open the chats if it is already signed in; otherwise wait and retry.
        const opened = resumed
          ? ({ operation: resumed } as OpenedLogin)
          : await openWhenFree(login, strategy, {
              signal: controller.signal,
              wait: pause,
              waiting: () => setAccountBusy(true),
              signedIn: accountSignedIn,
            });
        if (controller.signal.aborted) {
          if (opened.operation)
            await connection.session.client.cancelOperation(account, opened.operation.id);
          return;
        }
        setAccountBusy(false);
        if (opened.alreadySignedIn) {
          connection.clearLogout(account);
          await signedIn();
          return;
        }
        const op = opened.operation;
        setUsed(login.strategy);
        operationId.current = op.id;
        let generation = 0;
        while (!controller.signal.aborted) {
          const current = await connection.session.client.operation(
            account,
            op.id,
            controller.signal,
          );
          if (controller.signal.aborted) return;
          setOperation(current);
          if (connection.simulator) {
            const now = await simulatorClock().catch(() => null);
            if (controller.signal.aborted) return;
            setClock(now);
          }
          const result = current.result as {
            qrAvailable?: boolean;
            qrGeneration?: number;
          } | null;
          if (current.state === "succeeded") {
            login.complete(op.id);
            connection.clearLogout(account);
            operationId.current = null;
            await signedIn();
            return;
          }
          if (
            [
              "failed",
              "expired",
              "rejected",
              "cancelled",
              "needs_login",
            ].includes(current.state)
          ) {
            login.complete(op.id);
            operationId.current = null;
            return;
          }
          if (result?.qrAvailable && result.qrGeneration !== generation) {
            const bytes = await connection.session.client.qr(
              account,
              op.id,
              result.qrGeneration,
            );
            if (controller.signal.aborted) return;
            if (url) URL.revokeObjectURL(url);
            url = URL.createObjectURL(
              new Blob([new Uint8Array(bytes).buffer], { type: "image/png" }),
            );
            setQr(url);
            setQrShown(true);
            generation = result.qrGeneration ?? 1;
          }
          await pause(650, controller.signal);
        }
      } catch (e) {
        if (!controller.signal.aborted) setError(readableError(e));
      }
    })();
    return () => {
      controller.abort();
      if (url) URL.revokeObjectURL(url);
      const id = operationId.current;
      operationId.current = null;
      if (id)
        void connection.session.client
          .cancelOperation(account, id)
          .catch(() => {});
    };
  }, [account, attempt, strategy, started]);
  const state = operation?.state;
  const terminal = [
    "failed",
    "expired",
    "rejected",
    "cancelled",
    "needs_login",
  ].includes(state ?? "");
  // Retrying `auto` repeats the saved sign-in. When it ended without showing a
  // QR code (refused, or the phone prompt went unanswered or was declined),
  // offer one for this same account so its profile and chats stay in place.
  const offerQr = terminal && state !== "cancelled" && used === "auto" && !qrShown;
  const failure = operation?.result as {
    code?: string;
    service?: string;
    serviceCode?: number;
  } | null;
  // Codes, not prose: they identify the refusal in a bug report.
  const failureDetails =
    state === "failed"
      ? [failure?.code, failure?.service, failure?.serviceCode]
          .filter((part) => part !== undefined && part !== null)
          .join(" · ")
      : "";
  const expiresAt = (operation?.result as { expiresAt?: number } | null)
    ?.expiresAt;
  const remaining =
    typeof expiresAt === "number"
      ? Math.max(0, expiresAt - (clock ?? Math.floor(Date.now() / 1000)))
      : null;
  async function simulate(status: string) {
    setBusy(true);
    try {
      await control({ op: "login", account, status });
      if (status === "expired") setQr("");
    } catch {
      setError(t("main.simulatorControlFailed"));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <button className="step-back" onClick={cancel}>
        <Icon name="back" /> {t("main.back")}
      </button>
      <div className="welcome-heading">
        <h1>
          {idle
            ? t("main.signWechat")
            : state === "awaiting_approval"
            ? t("main.confirmSignWechat")
            : state === "expired"
            ? t("main.qrCodeExpired")
            : terminal
            ? t("main.signCouldNotFinish")
            : !qr
            ? t("main.signing")
            : t("main.signWechat")}
        </h1>
        <p>
          {idle && !error
            ? t("main.signInWhenReady")
            : accountBusy && !error
            ? t("main.accountBusyTryingAgain")
            : connection.simulator
            ? t("main.simulatorQrOnlyCannotSign")
            : state === "awaiting_approval"
            ? t("main.openWechatPhoneConfirmSign")
            : qr
            ? t("main.wechatPhoneTapThenScan")
            : terminal
            ? t("main.trySigningAgain")
            : t("main.tryingSavedWechatSign")}
        </p>
      </div>
      {!idle && (
      <div className="account-link-card">
        {state === "awaiting_approval" ? (
          <div className="approval-symbol">
            <Icon name="check" />
          </div>
        ) : qr && !terminal ? (
          <img
            className="login-qr"
            src={qr}
            alt={
              connection.simulator
                ? t("main.simulatorSignQrCode")
                : t("main.wechatSignQrCode")
            }
            data-qr-generation={
              (operation?.result as { qrGeneration?: number } | null)
                ?.qrGeneration
            }
            data-expires-at={expiresAt}
          />
        ) : (
          <p>
            {terminal
              ? t("main.tryAgainContinue")
              : t("main.connecting")}
          </p>
        )}
      </div>
      )}
      {qr && !terminal && state !== "awaiting_approval" && (
        <p className="qr-expiry" role="status">
          {remaining === 0
            ? t("main.refreshingCode")
            : remaining !== null && (!connection.simulator || clock !== null)
              ? t("main.codeRefreshIn", {
                  time: `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, "0")}`,
                })
              : t("main.codeRefreshSoon")}
        </p>
      )}
      {failureDetails && (
        <p className="login-failure-details">
          {t("main.signInFailureDetails", { details: failureDetails })}
        </p>
      )}
      {error && <ErrorNotice>{error}</ErrorNotice>}
      {idle && !error ? (
        <>
          <button
            className="continue-button"
            onClick={() => {
              setStrategy("auto");
              setStarted(true);
            }}
          >
            {t("main.sign")}
          </button>
          <button
            className="quiet-button"
            onClick={() => {
              setStrategy("qr");
              setStarted(true);
            }}
          >
            {t("main.signInWithQrInstead")}
          </button>
        </>
      ) : terminal || error ? (
        <>
          <button
            className="continue-button"
            onClick={() => {
              // Retrying a sign-in that ran (even a resumed one) starts a new
              // one the same way. An error before any attempt only checks again.
              if (operation) {
                setStrategy(used);
                setStarted(true);
              }
              setAttempt((a) => a + 1);
            }}
          >
            {t("main.tryAgain")}
          </button>
          {offerQr && (
            <button
              className="quiet-button"
              onClick={() => {
                setStrategy("qr");
                setStarted(true);
                setAttempt((a) => a + 1);
              }}
            >
              {t("main.signInWithQrInstead")}
            </button>
          )}
        </>
      ) : connection.simulator ? (
        <div className="sim-phone">
          <span>{t("main.simulatedPhone")}</span>
          <button
            className="continue-button"
            disabled={busy || !qr}
            onClick={() =>
              void simulate(
                state === "awaiting_approval" ? "approved" : "scanned",
              )
            }
          >
            {state === "awaiting_approval"
              ? t("main.simulatePhoneApproval")
              : t("main.simulateScan")}{" "}
            <Icon name="chevron" />
          </button>
          {state !== "awaiting_approval" && (
            <details className="sim-login-tools">
              <summary>
                {t("main.simulatorTestControls")}
              </summary>
              <button
                className="quiet-button"
                disabled={busy || !qr}
                onClick={() => void simulate("expired")}
              >
                {t("main.simulateCodeExpiry")}
              </button>
            </details>
          )}
        </div>
      ) : (
        <p className="field-help">
          {t("main.chatsOpenAutomaticallyAfterSign")}
        </p>
      )}
    </>
  );
}
