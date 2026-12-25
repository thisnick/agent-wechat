/** A change of a draft or receipt that IndexedDB hasn't confirmed yet. */
export type UnsavedChange = {
  /** When it was made, comparable with the stored row's `lastUsed`. */
  at: number;
  /** The new value, or `null` if it was removed. */
  data: unknown;
};
type Entry = UnsavedChange & { name: string };

/**
 * Notes of changes on their way to IndexedDB. IndexedDB writes are queued, so a reload
 * can come before them and bring back an older record. The notes are in the tab's
 * `sessionStorage`, which is written at once and survives a reload.
 */
export class UnsavedState {
  private storage?: Storage;
  private prefix: string;
  /** The latest change of each record that this page has noted. */
  private noted = new Map<string, number>();
  constructor(storage: Storage | undefined, namespace: readonly string[]) {
    this.storage = storage;
    this.prefix = `agentwechat-unsaved:${JSON.stringify(namespace)}:`;
  }
  note(name: string, change: UnsavedChange) {
    this.noted.set(name, change.at);
    try {
      this.storage?.setItem(this.prefix + name, JSON.stringify(change));
    } catch {
      // Storage can be full. An older note must not stand for this change.
      this.remove(name);
    }
  }
  /** Drops the note of the change made at `at`, unless a later change replaced it. */
  saved(name: string, at: number) {
    if (this.noted.get(name) !== at) return;
    this.discard(name);
  }
  /** The changes that an earlier page of this tab couldn't save. */
  entries(): Entry[] {
    const found: Entry[] = [];
    try {
      for (let index = 0; index < (this.storage?.length ?? 0); index++) {
        const key = this.storage?.key(index);
        if (!key?.startsWith(this.prefix)) continue;
        const change = JSON.parse(this.storage?.getItem(key) ?? "null") as UnsavedChange | null;
        if (typeof change?.at === "number") found.push({ name: key.slice(this.prefix.length), at: change.at, data: change.data ?? null });
      }
    } catch {
      // Storage can be disabled.
    }
    return found;
  }
  /** Drops a note that a later stored record replaces. */
  discard(name: string) {
    this.noted.delete(name);
    this.remove(name);
  }
  private remove(name: string) {
    try {
      this.storage?.removeItem(this.prefix + name);
    } catch {}
  }
}
