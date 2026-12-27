// A client of the hub's event stream that can stop reading without closing its
// connection, for the soak's slow-client check.
import http from "node:http";

// The one kind of event the hub removes again: the next progress report of a
// media job replaces the one before (`job_updated_event` in wechat-store). A
// client that keeps reading can see events that are gone when read later.
const REPLACED = "job.updated";

/**
 * What is wrong with the `events` a stream client received, given the `stored`
 * ones once no more were added. Both are lists of `{cursor, kind}`; what came
 * after the last stored one is left out.
 */
export function streamFindings(events, stored) {
  const last = Number(stored.at(-1)?.cursor ?? 0);
  const received = events.filter((event) => Number(event.cursor) <= last);
  const findings = [];
  for (const [index, event] of received.entries()) {
    if (index > 0 && Number(event.cursor) <= Number(received[index - 1].cursor))
      findings.push(`event ${event.cursor} came after event ${received[index - 1].cursor}`);
  }
  const got = new Set(received.map((event) => event.cursor));
  for (const event of stored) if (!got.has(event.cursor)) findings.push(`event ${event.cursor} (${event.kind}) never came`);
  const kept = new Set(stored.map((event) => event.cursor));
  for (const event of received)
    if (event.kind !== REPLACED && !kept.has(event.cursor)) findings.push(`event ${event.cursor} (${event.kind}) came but isn't stored`);
  return findings;
}

export class StreamClient {
  /** The events received, in order, as `{cursor, kind}`. */
  events = [];
  /** Whether the hub closed the stream. */
  closed = false;
  #response;
  #request;
  #rest = "";

  /** Connects from the event after `cursor`; resolves once the stream has started. */
  async open(endpoint, token, account, cursor) {
    const headers = { Authorization: `Bearer ${token}`, Accept: "text/event-stream" };
    this.#request = http.get(`${endpoint}/v1/accounts/${account}/events/stream?after=${cursor}`, { headers, agent: false });
    this.#response = await new Promise((resolve, reject) => {
      this.#request.once("response", resolve);
      this.#request.once("error", reject);
    });
    if (this.#response.statusCode !== 200) throw new Error(`event stream answered ${this.#response.statusCode}`);
    this.#response.setEncoding("utf8");
    this.#response.on("data", (text) => this.#read(text));
    for (const event of ["close", "error"]) {
      this.#response.on(event, () => {
        this.closed = true;
      });
    }
    this.#request.on("error", () => {});
    return this;
  }

  /** Stops reading; the connection stays open and fills up. */
  pause() {
    this.#response.pause();
  }

  resume() {
    this.#response.resume();
  }

  close() {
    this.#request.destroy();
  }

  /** Whether the event `cursor` or a later one has come. */
  reached(cursor) {
    return Number(this.events.at(-1)?.cursor ?? 0) >= Number(cursor);
  }

  #read(text) {
    const lines = (this.#rest + text).split("\n");
    this.#rest = lines.pop();
    for (const line of lines) {
      if (!line.startsWith("data:")) continue;
      const { cursor, kind } = JSON.parse(line.slice(5));
      this.events.push({ cursor, kind });
    }
  }
}
