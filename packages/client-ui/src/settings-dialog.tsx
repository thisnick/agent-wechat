import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import type { Connection } from "./connection.ts";
import { desktop, type LocalHubStatus } from "./desktop.ts";
import { t } from "./i18n.ts";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import type { Account, HubSession, SessionState } from "./session.ts";
import { SettingsAccessKeysTab } from "./settings-access-keys-tab.tsx";
import { SettingsAccountsTab } from "./settings-accounts-tab.tsx";
import { useDesktopSettingsStore } from "./settings-desktop-store.ts";
import { SettingsGeneralTab } from "./settings-general-tab.tsx";
import { SettingsHubsTab } from "./settings-hubs-tab.tsx";
import { Icon, type IconName } from "./ui.tsx";
import "./settings-dialog.css";
import "./settings-sections.css";
import "./settings-access-keys.css";

export type SettingsSection = "general" | "accounts" | "access-keys" | "hubs";

const SECTIONS: readonly { id: SettingsSection; icon: IconName }[] = [
  { id: "general", icon: "sliders" },
  { id: "accounts", icon: "people" },
  { id: "access-keys", icon: "key" },
  { id: "hubs", icon: "server" },
];

function sectionLabel(section: SettingsSection): string {
  switch (section) {
    case "general":
      return t("settings.tabGeneral");
    case "accounts":
      return t("main.accounts");
    case "access-keys":
      return t("settings.tabAccessKeys");
    case "hubs":
      return t("settings.tabHubs");
  }
}

/** Unified Settings modal organized into four scope-aligned tabs: General, Accounts, Access keys, and Hubs. */
export function SettingsDialog({
  connection,
  session,
  state,
  account,
  simulator,
  theme,
  setTheme,
  onClose,
  onOpenAccount,
  onAddAccount,
  addingAccount = false,
  onActiveAccountLeft,
  onActiveAccountSignOutPending,
  onConnect,
  disconnect,
  isLocalActive,
  localHubStatus,
  focusTroubleshoot = false,
  initialSection,
  initialAccountId,
  supportIssueUrl,
  canPeekChat = false,
}: {
  connection: Connection;
  session: HubSession;
  state: SessionState;
  account: Account | undefined;
  simulator: boolean;
  theme: string;
  setTheme: (theme: string) => void;
  onClose: () => void;
  onOpenAccount: (account: Account) => void;
  onAddAccount: () => void;
  addingAccount?: boolean;
  onActiveAccountLeft?: (account: Account, reason: "signedOut" | "removed") => void;
  onActiveAccountSignOutPending?: (account: Account, pending: boolean) => void;
  onConnect: (connection: Connection) => void;
  disconnect: (openSettings?: boolean) => void;
  isLocalActive: boolean;
  localHubStatus: LocalHubStatus | null;
  focusTroubleshoot?: boolean;
  initialSection?: SettingsSection;
  initialAccountId?: string | null;
  supportIssueUrl: string;
  canPeekChat?: boolean;
}) {
  const titleId = useId();
  const tabIdPrefix = useId();
  const [section, setSection] = useState<SettingsSection>(() => (focusTroubleshoot ? "hubs" : (initialSection ?? "general")));
  const [selectedAccountId, setSelectedAccountId] = useState<string | null>(() => initialAccountId ?? account?.id ?? state.accounts[0]?.id ?? null);
  const hubKey = `${connection.endpoint}\0${connection.serverId}`;
  const [keyCountState, setKeyCountState] = useState<{ hub: string; count: number | null }>({ hub: hubKey, count: null });
  const activeKeyCount = keyCountState.hub === hubKey ? keyCountState.count : null;
  const handleActiveKeyCountChange = useCallback(
    (count: number | null) => {
      setKeyCountState((prev) => (prev.hub === hubKey && prev.count === count ? prev : { hub: hubKey, count }));
    },
    [hubKey],
  );
  const [hasUnsavedKeySecret, setHasUnsavedKeySecret] = useState(false);
  const [pendingLeaveAction, setPendingLeaveAction] = useState<null | { type: "close" } | { type: "section"; section: SettingsSection }>(null);
  const [peeking, setPeeking] = useState(false);
  const paneRef = useRef<HTMLDivElement | null>(null);
  const isPeeking = peeking && canPeekChat && section === "general";

  const desktopStore = useDesktopSettingsStore({
    enabled: desktop,
    manageLocal: false,
    onConnection: onConnect,
    onDisconnect: () => disconnect(false),
  });

  useEffect(() => {
    if (focusTroubleshoot) setSection("hubs");
  }, [focusTroubleshoot]);

  useEffect(() => {
    if (initialAccountId) setSelectedAccountId(initialAccountId);
  }, [initialAccountId]);

  useEffect(() => {
    if (selectedAccountId && state.accounts.some((item) => item.id === selectedAccountId)) return;
    setSelectedAccountId(account?.id ?? state.accounts[0]?.id ?? null);
  }, [account?.id, selectedAccountId, state.accounts]);

  const activeDesktopConnection = desktopStore.settings?.connections.find((item) => item.id === desktopStore.settings?.active);
  const hubLabel = simulator
    ? t("main.simulator2")
    : desktop && activeDesktopConnection
      ? activeDesktopConnection.name
      : isLocalActive
        ? t("settings.thisDeviceHub")
        : "agent-wechat hub";

  const localProblem =
    desktop &&
    (desktopStore.localStatus.state === "crashed" ||
      desktopStore.localStatus.state === "failed" ||
      desktopStore.localStatus.state === "official_conflict" ||
      desktopStore.localStatus.leftover);

  const headerSubtitle = account
    ? t("settings.subtitleSignedIn", { account: account.alias || account.id, hub: hubLabel })
    : t("settings.subtitleHubOnly", { hub: hubLabel });

  function applySection(next: SettingsSection) {
    setSection(next);
    if (next !== "general") setPeeking(false);
    desktopStore.clearFeedback();
    paneRef.current?.scrollTo({ top: 0 });
  }

  function selectSection(next: SettingsSection): boolean {
    if (next === section) return true;
    if (section === "access-keys" && hasUnsavedKeySecret) {
      setPendingLeaveAction({ type: "section", section: next });
      return false;
    }
    applySection(next);
    return true;
  }

  function requestClose() {
    if (section === "access-keys" && hasUnsavedKeySecret) {
      setPendingLeaveAction({ type: "close" });
      return;
    }
    onClose();
  }

  function handleSecretDismissed() {
    const pending = pendingLeaveAction;
    setPendingLeaveAction(null);
    setHasUnsavedKeySecret(false);
    if (!pending) return;
    if (pending.type === "close") {
      onClose();
    } else {
      applySection(pending.section);
    }
  }

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let nextIndex: number | null = null;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") nextIndex = (index + 1) % SECTIONS.length;
    else if (event.key === "ArrowUp" || event.key === "ArrowLeft") nextIndex = (index - 1 + SECTIONS.length) % SECTIONS.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = SECTIONS.length - 1;
    if (nextIndex === null) return;
    event.preventDefault();
    const target = SECTIONS[nextIndex];
    if (selectSection(target.id)) {
      document.getElementById(`${tabIdPrefix}-tab-${target.id}`)?.focus();
    }
  }

  function renderTabs() {
    return SECTIONS.map((item, index) => {
      const selected = section === item.id;
      const badge =
        item.id === "accounts" && state.accounts.length > 0
          ? String(state.accounts.length)
          : item.id === "access-keys" && activeKeyCount !== null && activeKeyCount > 0
            ? String(activeKeyCount)
            : item.id === "hubs" && desktop && desktopStore.settings && !localProblem
              ? String(desktopStore.settings.connections.length)
              : null;
      return (
        <button
          key={item.id}
          id={`${tabIdPrefix}-tab-${item.id}`}
          type="button"
          role="tab"
          aria-selected={selected}
          aria-controls={selected ? `${tabIdPrefix}-panel-${item.id}` : undefined}
          tabIndex={selected ? 0 : -1}
          className={`settings-nav-tab${selected ? " is-active" : ""}`}
          onClick={() => selectSection(item.id)}
          onKeyDown={(event) => handleTabKeyDown(event, index)}
        >
          <Icon name={item.icon} />
          <span className="settings-nav-label">{sectionLabel(item.id)}</span>
          {item.id === "hubs" && localProblem ? (
            <span className="settings-nav-alert" role="img" aria-label={t("settings.localHubNeedsAttention")} title={t("settings.localHubNeedsAttention")} />
          ) : badge ? (
            <span className="settings-nav-count">{badge}</span>
          ) : null}
        </button>
      );
    });
  }

  function handleSignedOut(target: Account) {
    session.deactivate(target.id);
    if (account?.id === target.id) {
      onActiveAccountLeft?.(target, "signedOut");
    }
  }

  function handleRemoved(target: Account) {
    session.deactivate(target.id);
    if (account?.id === target.id) {
      onActiveAccountLeft?.(target, "removed");
    }
  }

  function handleSignOutPending(target: Account, pending: boolean) {
    if (account?.id === target.id) {
      onActiveAccountSignOutPending?.(target, pending);
    }
  }

  return (
    <Dialog className="settings-dialog" size="xl" padded={false} peeking={isPeeking} labelledBy={titleId} closeOnBackdrop onClose={requestClose}>
      <ModalHeader title={t("main.settings")} titleId={titleId} subtitle={headerSubtitle} onClose={requestClose} closeLabel={t("main.closeSettings")} />
      <div className="settings-layout">
        <nav className="settings-rail">
          <div className="settings-rail-tabs" role="tablist" aria-label={t("settings.sectionsLabel")}>
            {renderTabs()}
          </div>
        </nav>

        <div
          ref={paneRef}
          id={`${tabIdPrefix}-panel-${section}`}
          role="tabpanel"
          aria-labelledby={`${tabIdPrefix}-tab-${section}`}
          className="settings-content-pane"
        >
          {section === "general" && (
            <SettingsGeneralTab
              connection={connection}
              simulator={simulator}
              theme={theme}
              setTheme={setTheme}
              desktopStore={desktopStore}
              supportIssueUrl={supportIssueUrl}
              canPeekChat={canPeekChat}
              onPeekingChange={setPeeking}
            />
          )}
          {section === "accounts" && (
            <SettingsAccountsTab
              connection={connection}
              state={state}
              hubLabel={hubLabel}
              activeAccountId={account?.id}
              selectedAccountId={selectedAccountId}
              onSelectAccount={setSelectedAccountId}
              onOpenAccount={onOpenAccount}
              onAddAccount={onAddAccount}
              addingAccount={addingAccount}
              onAccountSignedOut={handleSignedOut}
              onAccountRemoved={handleRemoved}
              onAccountSignOutPending={handleSignOutPending}
              onSwitchToHubs={() => selectSection("hubs")}
              onOpenGeneral={() => selectSection("general")}
            />
          )}
          {section === "access-keys" && (
            <SettingsAccessKeysTab
              connection={connection}
              state={state}
              hubLabel={hubLabel}
              activeAccountId={account?.id}
              isLocalActive={isLocalActive}
              desktopStore={desktopStore}
              onSwitchToHubs={() => selectSection("hubs")}
              onActiveCountChange={handleActiveKeyCountChange}
              externalDismissPrompt={pendingLeaveAction !== null}
              onUnsavedSecretChange={setHasUnsavedKeySecret}
              onCancelDismissPrompt={() => setPendingLeaveAction(null)}
              onSecretDismissed={handleSecretDismissed}
            />
          )}
          {section === "hubs" && (
            <SettingsHubsTab
              connection={connection}
              state={state}
              simulator={simulator}
              isLocalActive={isLocalActive}
              localHubStatus={localHubStatus}
              focusTroubleshoot={focusTroubleshoot}
              desktopStore={desktopStore}
              onConnect={onConnect}
              onDisconnect={() => disconnect(false)}
              onOpenAccessKeys={() => selectSection("access-keys")}
              supportIssueUrl={supportIssueUrl}
            />
          )}
        </div>
      </div>
    </Dialog>
  );
}
