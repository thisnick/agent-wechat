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
  constructor(storage: Storage | undefined, namespace: readonly string[]) {
    this.storage = storage;
    this.prefix = `agentwechat-unsaved:${JSON.stringify(namespace)}:`;
  }
  note(name: string, change: UnsavedChange) {
    try {
      this.storage?.setItem(this.prefix + name, JSON.stringify(change));
    } catch {
      // Storage can be full. An older note must not stand for this change.
      this.discard(name);
    }
  }
  /** Drops the note of the change made at `at`, unless a later change replaced it. */
  saved(name: string, at: number) {
    if (this.read(name)?.at === at) this.discard(name);
  }
  /** The changes that an earlier page of this tab couldn't save. */
  entries(): Entry[] {
    return this.names().flatMap((name) => {
      const change = this.read(name);
      if (change) return [{ name, ...change }];
      this.discard(name);
      return [];
    });
  }
  /** Drops a note that a later stored record replaces. */
  discard(name: string) {
    try {
      this.storage?.removeItem(this.prefix + name);
    } catch {}
  }
  private names(): string[] {
    try {
      const keys = Array.from({ length: this.storage?.length ?? 0 }, (_, index) => this.storage?.key(index) ?? "");
      return keys.filter((key) => key.startsWith(this.prefix)).map((key) => key.slice(this.prefix.length));
    } catch {
      return []; // Storage can be disabled.
    }
  }
  private read(name: string): UnsavedChange | undefined {
    try {
      const change = JSON.parse(this.storage?.getItem(this.prefix + name) ?? "null") as UnsavedChange | null;
      return typeof change?.at === "number" ? { at: change.at, data: change.data ?? null } : undefined;
    } catch {
      return undefined;
    }
  }
}
