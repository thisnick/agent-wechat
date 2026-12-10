// Typed access to the account event log. `NativeEvent` keeps `kind: string`
// and untyped `data`, so a newer daemon's kinds still arrive; these helpers
// narrow an event to the kinds and payloads this SDK was generated with.
import type { NativeConsumerEventKind, NativeEvent, NativeEventOf, NativeKnownEvent } from "./native.generated.js";
import { NATIVE_CONSUMER_EVENT_KINDS, NATIVE_DIAGNOSTIC_EVENT_KINDS } from "./native.generated.ts";

export { NATIVE_CONSUMER_EVENT_KINDS, NATIVE_DIAGNOSTIC_EVENT_KINDS } from "./native.generated.ts";

const known: ReadonlySet<string> = new Set<string>([...NATIVE_CONSUMER_EVENT_KINDS, ...NATIVE_DIAGNOSTIC_EVENT_KINDS]);

/**
 * The event as a `NativeKnownEvent`, which narrows on `kind` to that kind's typed
 * `data`, or `undefined` when this SDK does not know the kind (a newer daemon may
 * send one; ignore it).
 */
export function knownEvent(event: NativeEvent): NativeKnownEvent | undefined {
  return known.has(event.kind) ? (event as NativeKnownEvent) : undefined;
}

/** Whether `event` is of consumer kind `kind`, narrowing its `data` to that kind's payload. */
export function isEventKind<K extends NativeConsumerEventKind>(event: NativeEvent, kind: K): event is NativeEventOf<K> {
  return event.kind === kind;
}
