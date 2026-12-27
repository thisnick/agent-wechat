import { useEffect, useSyncExternalStore } from "react";
import { isClawBotChat, NativeApiError, type NativeContact, type NativeGroupMember, type NativeWeChatClient } from "@agent-wechat/shared";
import { inventory } from "./session-refresh.ts";
import { pause } from "./session-reveal.ts";

/** Single-contact reads in flight at once. */
const CONCURRENT_READS = 4;
/** More changed contacts than this reload the friend list instead of being read one by one. */
const MAX_CHANGED_READS = 8;
/** Contact events are gathered this long before anything is read. */
const CHANGES_DEBOUNCE_MS = 50;
/** Least time between two friend-list reloads that a burst of contact events causes. */
const BURST_RELOAD_GAP_MS = 2000;
/** A failed lookup is not repeated for this long. */
const LOOKUP_RETRY_MS = 60_000;
/** A lookup slower than this stops hiding the person's ID. */
const LOOKUP_PATIENCE_MS = 2000;
/** Shown for a name that is being looked up. It keeps the line's height. */
export const PENDING_NAME = "\u00a0";

/** How much of a person has been read: their name from a group's member list, or their whole contact. */
type Depth = "none" | "name" | "contact";

type Lookup = {
  name?: string;
  read: Depth;
  /** The depth last asked for. */
  wanted: Exclude<Depth, "none">;
  /** Whether a screen asked for the name, which a group's member list may know. */
  naming: boolean;
  /** The member list last searched for the name. */
  searched?: MemberNames;
  running: boolean;
  /** Set when the running lookup has taken too long to keep a placeholder up. */
  overdue: boolean;
  failedAt?: number;
  /** Raised when the person may have changed, so that an answer already on its way is asked for again. */
  revision: number;
  timer?: ReturnType<typeof setTimeout>;
  waiting: (() => void)[];
};

type MemberNames = { names: Promise<Map<string, string>>; failedAt?: number };

type Scope = {
  account: string;
  generation: number;
  abort: AbortController;
  friendsSettled: Promise<void>;
  settleFriends: () => void;
};

type ChangeBatch = { ids: Set<string>; done: Promise<void> };

export type SessionPeopleDeps = {
  client: Pick<NativeWeChatClient, "contact" | "groupMembers">;
  isCurrent: (account: string, generation: number) => boolean;
  selectedThread: () => string | null;
  ownUsername: () => string | null | undefined;
  /** Publish the contacts, or only that a name became known when omitted. */
  publish: (contacts?: NativeContact[]) => void;
  capturePrivacy: (account: string) => (contacts: NativeContact[]) => void;
  /** Resolves once no friend-list load that began before this call is running. */
  friendsIdle: () => Promise<void>;
  reloadFriends: (account: string, generation: number) => Promise<void>;
  now: () => number;
};

function isFriend(contact: NativeContact): boolean {
  return contact.relation === "friend" || contact.relation === undefined;
}

/** Whether an ID can name a person with a contact record. */
function isPerson(id: string): boolean {
  return !!id && id !== "filehelper" && !id.endsWith("chatroom") && !isClawBotChat(id);
}

/** What `contacts` shows as the person's name when their row comes from a group's member list. */
function memberName(member: NativeGroupMember): string | null {
  const { displayName, roomDisplayName, nickname, username } = member;
  // `displayName` prefers the private remark, then the name in the group. Only the remark is shown outside the group.
  const remark = displayName !== roomDisplayName && displayName !== nickname && displayName !== username ? displayName : null;
  return remark || nickname || roomDisplayName || null;
}

function withoutPrivacy({ privacy, privacyVersion, privacyPending, ...contact }: NativeContact): NativeContact {
  return contact;
}

/** Whether two saved rows of a friend sit at the same place in the hub's list. */
function samePlace(left: NativeContact, right: NativeContact): boolean {
  return left.displayName === right.displayName && left.remark === right.remark && left.nickname === right.nickname;
}

/**
 * The people of the active account: every friend, in the hub's order, and the others the
 * screen has asked for. `SessionState.contacts` holds both.
 *
 * An account can have saved far more people than friends, such as everyone in its groups, so
 * those are read only when something shows them: a group's member list names its senders in one
 * read, and anyone else is read once by ID. Asking again repeats nothing until the person changes.
 */
export class SessionPeople {
  private readonly deps: SessionPeopleDeps;
  private scope?: Scope;
  private friends: NativeContact[] = [];
  private others = new Map<string, NativeContact>();
  private index = new Map<string, NativeContact>();
  private lookups = new Map<string, Lookup>();
  private members = new Map<string, MemberNames>();
  private reads = 0;
  private readQueue: (() => void)[] = [];
  private notifying = false;
  private contactsChanged = false;
  private openBatch?: ChangeBatch;
  private lastBatch?: Promise<void>;
  private lastBurstAt = -Infinity;
  /** Whether this session has read the friend list yet. */
  private listed = false;
  /** Raised with each friend list and each `expire`, which are newer than a contact read that began before. */
  private epoch = 0;

  constructor(deps: SessionPeopleDeps) {
    this.deps = deps;
  }

  start(account: string, generation: number): void {
    this.stop();
    let settleFriends = () => {};
    const friendsSettled = new Promise<void>((resolve) => {
      settleFriends = resolve;
    });
    this.scope = { account, generation, abort: new AbortController(), friendsSettled, settleFriends };
  }

  stop(): void {
    this.scope?.abort.abort();
    this.scope?.settleFriends();
    this.scope = undefined;
    for (const lookup of this.lookups.values()) this.finish(lookup);
    this.friends = [];
    this.others.clear();
    this.index.clear();
    this.lookups.clear();
    this.members.clear();
    this.openBatch = undefined;
    this.lastBatch = undefined;
    this.lastBurstAt = -Infinity;
    this.listed = false;
    this.epoch++;
  }

  /** Show the people saved by the last session until they are read again. */
  restore(contacts: NativeContact[]): NativeContact[] {
    this.friends = contacts.filter(isFriend);
    this.others = new Map(contacts.filter((contact) => !isFriend(contact)).map((contact) => [contact.id, contact]));
    return this.contacts();
  }

  /** Replace the friend list, keeping the other people that were asked for. */
  setFriends(contacts: NativeContact[]): NativeContact[] {
    this.listed = true;
    this.epoch++;
    this.friends = contacts.map(withoutPrivacy);
    const listed = new Set(this.friends.map((contact) => contact.id));
    // What was read about someone before they were a friend must not count if they stop being one.
    for (const id of listed) this.lookups.delete(id);
    for (const id of this.others.keys()) if (!this.lookups.has(id)) this.others.delete(id);
    const merged = this.contacts();
    this.friendsSettled();
    this.openCurrent();
    return merged;
  }

  /** The first friend-list load ended, so anyone not listed is not a known friend. */
  friendsSettled(): void {
    this.scope?.settleFriends();
  }

  hasFriends(): boolean {
    return this.friends.length > 0;
  }

  /** A name that is already known. Reads nothing. */
  knownName(id: string | null | undefined): string | undefined {
    if (!id) return undefined;
    const saved = this.index.get(id);
    return (saved && isFriend(saved) ? saved.displayName : this.lookups.get(id)?.name || saved?.displayName) || undefined;
  }

  /**
   * The name to show for a person, or `fallback` when the caller has one. A person who is not a
   * friend is looked up; until that ends this is `PENDING_NAME`, and undefined when nobody is found.
   */
  name(id: string, fallback?: string | null): string | undefined {
    const known = this.knownName(id) || fallback || undefined;
    if (fallback || !isPerson(id) || this.isListedFriend(id)) return known;
    const lookup = this.need(id, "name");
    return known ?? (lookup?.running && !lookup.overdue ? PENDING_NAME : undefined);
  }

  /** Read the person's contact, which then appears in `SessionState.contacts`, unless they are a friend. */
  open(id: string | null | undefined): void {
    if (id && isPerson(id) && !this.isListedFriend(id)) this.need(id, "contact");
  }

  /** Whether the person's contact is known to be saved or missing. */
  settled(id: string): boolean {
    if (!isPerson(id) || this.isListedFriend(id)) return true;
    const lookup = this.lookups.get(id);
    return !!lookup && !lookup.running && (lookup.read === "contact" || lookup.failedAt !== undefined);
  }

  /** Look up several people and wait until each is named, missing or taking too long. */
  async named(ids: Iterable<string>): Promise<void> {
    const waits: Promise<void>[] = [];
    for (const id of new Set(ids)) {
      this.name(id);
      const lookup = this.lookups.get(id);
      if (lookup?.running && !lookup.overdue) waits.push(new Promise((resolve) => lookup.waiting.push(resolve)));
    }
    await Promise.all(waits);
  }

  /** Saved people may have changed without saying who: read those still shown again. */
  expire(): void {
    this.epoch++;
    this.members.clear();
    for (const lookup of this.lookups.values()) this.outdate(lookup);
    this.openCurrent();
  }

  /** The members of a group, or of some group when omitted, were saved again. Whoever has no name is then looked up again. */
  membersChanged(group?: string | null): void {
    if (group) this.members.delete(group);
    else this.members.clear();
    this.notify();
  }

  /**
   * One contact changed. Reads that contact alone, and the friend list only when a friend was
   * added, removed or renamed, or when many contacts changed together.
   */
  changed(id: string): Promise<void> {
    if (!this.scope || id.endsWith("chatroom")) return Promise.resolve();
    this.openBatch ??= this.startBatch(this.scope);
    this.openBatch.ids.add(id);
    return this.openBatch.done;
  }

  /** Keep the account's own contact and the open chat's, unless they are friends. */
  private openCurrent(): void {
    this.open(this.deps.ownUsername());
    this.open(this.deps.selectedThread());
  }

  private outdate(lookup: Lookup): void {
    lookup.read = "none";
    lookup.failedAt = undefined;
    lookup.revision++;
  }

  private contacts(): NativeContact[] {
    const contacts = [...this.friends, ...this.others.values()];
    this.index = new Map(contacts.map((contact) => [contact.id, contact]));
    return contacts;
  }

  private isListedFriend(id: string): boolean {
    const saved = this.index.get(id);
    return !!saved && isFriend(saved);
  }

  /** Ask for a person, starting a lookup unless one is running, was enough, or just failed. */
  private need(id: string, wanted: Exclude<Depth, "none">): Lookup | undefined {
    const scope = this.scope;
    if (!scope) return undefined;
    let lookup = this.lookups.get(id);
    if (!lookup) {
      lookup = { read: "none", wanted, naming: false, running: false, overdue: false, revision: 0, waiting: [] };
      this.lookups.set(id, lookup);
    }
    if (wanted === "contact") lookup.wanted = wanted;
    else lookup.naming = true;
    const enough = lookup.read === "contact" || lookup.read === lookup.wanted;
    const resting = lookup.failedAt !== undefined && this.deps.now() - lookup.failedAt < LOOKUP_RETRY_MS;
    if (!lookup.running && ((!enough && !resting) || this.mayNameNow(lookup))) this.startLookup(scope, id, lookup);
    return lookup;
  }

  /** Whether nobody has told the person's name, and the open group's current member list has not been searched for it. */
  private mayNameNow(lookup: Lookup): boolean {
    const group = this.deps.selectedThread();
    if (!lookup.naming || lookup.name || !group?.endsWith("@chatroom")) return false;
    const list = this.members.get(group);
    return !list || list !== lookup.searched;
  }

  private startLookup(scope: Scope, id: string, lookup: Lookup): void {
    lookup.running = true;
    lookup.overdue = false;
    lookup.failedAt = undefined;
    lookup.timer = setTimeout(() => {
      lookup.overdue = true;
      for (const resolve of lookup.waiting.splice(0)) resolve();
      this.notify();
    }, LOOKUP_PATIENCE_MS);
    void this.lookUpLatest(scope, id, lookup)
      .catch(() => {
        lookup.failedAt = this.deps.now();
      })
      .finally(() => {
        this.finish(lookup);
        if (scope === this.scope) this.notify();
      });
  }

  private finish(lookup: Lookup): void {
    clearTimeout(lookup.timer);
    lookup.running = false;
    for (const resolve of lookup.waiting.splice(0)) resolve();
  }

  /** Look a person up, again when they changed meanwhile and nothing newer has answered. */
  private async lookUpLatest(scope: Scope, id: string, lookup: Lookup): Promise<void> {
    let revision: number;
    do {
      revision = lookup.revision;
      await this.lookUp(scope, id, lookup).catch((error: unknown) => {
        if (revision === lookup.revision) throw error;
      });
      if (scope !== this.scope || this.lookups.get(id) !== lookup) return;
      if (revision !== lookup.revision && lookup.read !== "contact") lookup.read = "none";
    } while (lookup.read === "none");
  }

  private async lookUp(scope: Scope, id: string, lookup: Lookup): Promise<void> {
    const { revision } = lookup;
    const answered = () => scope !== this.scope || this.lookups.get(id) !== lookup || (lookup.revision !== revision && lookup.read !== "none");
    if (lookup.naming) {
      const name = await this.nameInGroup(scope, id, lookup);
      if (answered()) return;
      if (name) {
        lookup.name = name;
        if (lookup.read === "none") lookup.read = "name";
        this.notify();
      }
      // The whole contact may have been asked for meanwhile.
      if (name && lookup.wanted === "name") return;
    }
    await scope.friendsSettled;
    if (answered()) return;
    if (this.isListedFriend(id)) {
      this.lookups.delete(id);
      return;
    }
    const contact = await this.readContact(scope, id);
    if (answered()) return;
    this.accept(id, contact);
    // Shown until the newer read ends.
    if (lookup.revision !== revision) lookup.read = "none";
    // Someone became a friend and no event has said so.
    else if (contact?.relation === "friend") void this.deps.reloadFriends(scope.account, scope.generation).catch(() => {});
  }

  /** Keep what a read of someone who is not a listed friend returned. */
  private accept(id: string, contact: NativeContact | null): void {
    const lookup = this.lookups.get(id);
    if (!lookup) return;
    lookup.read = "contact";
    lookup.failedAt = undefined;
    // A member the hub has no contact for keeps the name from the group's list.
    if (contact) lookup.name = contact.displayName || undefined;
    // A friend belongs in the friend list, at the place only the hub knows.
    if (contact && !isFriend(contact)) {
      this.others.set(id, withoutPrivacy(contact));
      this.contactsChanged = true;
    } else if (this.others.delete(id)) this.contactsChanged = true;
    this.notify();
  }

  /** The contact, or null when the hub has none. */
  private async readContact(scope: Scope, id: string): Promise<NativeContact | null> {
    if (this.reads >= CONCURRENT_READS) await new Promise<void>((resolve) => this.readQueue.push(resolve));
    else this.reads++;
    try {
      scope.abort.signal.throwIfAborted();
      return await this.deps.client.contact(scope.account, id, scope.abort.signal);
    } catch (error) {
      if (error instanceof NativeApiError && error.status === 404) return null;
      throw error;
    } finally {
      // Hand the slot over, or give it back.
      const next = this.readQueue.shift();
      if (next) next();
      else this.reads--;
    }
  }

  /** The person's name from the open group's member list, which is read once for everyone in it. */
  private async nameInGroup(scope: Scope, id: string, lookup: Lookup): Promise<string | undefined> {
    const group = this.deps.selectedThread();
    if (!group?.endsWith("@chatroom")) return undefined;
    let list = this.members.get(group);
    if (!list || (list.failedAt !== undefined && this.deps.now() - list.failedAt >= LOOKUP_RETRY_MS)) {
      const names = this.readMembers(scope, group).catch(() => {
        // No list to read: its people are read by ID instead.
        fresh.failedAt = this.deps.now();
        return new Map<string, string>();
      });
      const fresh: MemberNames = { names };
      this.members.set(group, fresh);
      list = fresh;
    }
    lookup.searched = list;
    return (await list.names).get(id);
  }

  private async readMembers(scope: Scope, group: string): Promise<Map<string, string>> {
    const { signal } = scope.abort;
    const page = await inventory((cursor) => this.deps.client.groupMembers(scope.account, group, { limit: 200, cursor }, signal));
    return new Map(
      page.items.flatMap((member) => {
        const name = memberName(member);
        return name ? [[member.id, name] as const] : [];
      }),
    );
  }

  /** Publish once for everything that became known in this turn. */
  private notify(): void {
    if (this.notifying) return;
    this.notifying = true;
    queueMicrotask(() => {
      this.notifying = false;
      if (!this.scope) return;
      const changed = this.contactsChanged;
      this.contactsChanged = false;
      this.deps.publish(changed ? this.contacts() : undefined);
    });
  }

  private startBatch(scope: Scope): ChangeBatch {
    const batch: ChangeBatch = { ids: new Set(), done: Promise.resolve() };
    const previous = this.lastBatch;
    batch.done = (async () => {
      await previous?.catch(() => {});
      const gap = this.lastBurstAt + BURST_RELOAD_GAP_MS - this.deps.now();
      await pause(Math.max(CHANGES_DEBOUNCE_MS, Math.min(gap, BURST_RELOAD_GAP_MS)), scope.abort.signal);
      // A load that is already running may have read these contacts before they changed.
      await this.deps.friendsIdle();
      if (this.openBatch === batch) this.openBatch = undefined;
      if (scope === this.scope && this.deps.isCurrent(scope.account, scope.generation)) await this.applyChanges(scope, [...batch.ids]);
    })();
    this.lastBatch = batch.done;
    return batch;
  }

  private async applyChanges(scope: Scope, ids: string[]): Promise<void> {
    // Until the friend list has been read once, any change is a reason to try again.
    if (!this.listed || ids.length > MAX_CHANGED_READS) {
      for (const id of ids) this.forget(id);
      try {
        await this.deps.reloadFriends(scope.account, scope.generation);
      } finally {
        this.lastBurstAt = this.deps.now();
      }
      return;
    }
    const placed = await Promise.all(
      ids.map((id) =>
        this.applyChange(scope, id).catch(() => {
          // Someone known not to be a friend is read again when next shown. Anyone else may be one.
          const stranger = this.lookups.has(id);
          this.forget(id);
          return stranger;
        }),
      ),
    );
    if (scope === this.scope && placed.includes(false)) await this.deps.reloadFriends(scope.account, scope.generation);
  }

  /** Read a changed contact. False when only the hub can tell how the friend list looks now. */
  private async applyChange(scope: Scope, id: string): Promise<boolean> {
    if (id === this.deps.ownUsername()) {
      // The account's own name also shows outside the contacts; a reload covers both.
      this.forget(id);
      return false;
    }
    const applyPrivacy = this.deps.capturePrivacy(scope.account);
    const { epoch } = this;
    const contact = await this.readContact(scope, id);
    if (scope !== this.scope) return true;
    // Whichever way this goes, nothing read before the change may answer for the person again.
    this.forget(id);
    // A friend list that began after this read has ended before it.
    if (epoch !== this.epoch) return true;
    const listed = this.friends.findIndex((friend) => friend.id === id);
    if (listed < 0) {
      if (contact && isFriend(contact)) return false;
      this.accept(id, contact);
      return true;
    }
    if (!contact || !isFriend(contact) || !samePlace(this.friends[listed], contact)) return false;
    this.friends = this.friends.map((friend) => (friend.id === id ? withoutPrivacy(contact) : friend));
    applyPrivacy([contact]);
    this.contactsChanged = true;
    this.notify();
    return true;
  }

  /** Drop what was read about one person, but keep showing it until they are read again. */
  private forget(id: string): void {
    // The lists name people nobody has asked for yet.
    for (const list of this.members.values()) void list.names.then((names) => names.delete(id));
    const lookup = this.lookups.get(id);
    if (lookup) this.outdate(lookup);
  }
}

type PeopleSession = { people: SessionPeople; subscribe: (listener: () => void) => () => void };

/** Read these people's contacts into `SessionState.contacts` while they are on screen. True once all are known or missing. */
export function usePeople(session: PeopleSession, ids: readonly (string | null | undefined)[]): boolean {
  const unsettled = useSyncExternalStore(session.subscribe, () => ids.filter((id) => id && !session.people.settled(id)).join("\n"));
  useEffect(() => {
    if (unsettled) for (const id of unsettled.split("\n")) session.people.open(id);
  }, [session, unsettled]);
  return !unsettled;
}
