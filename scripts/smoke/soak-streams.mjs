// A client of the hub's event stream that can stop reading without closing its
// connection, for the soak's slow-client check.
import http from "node:http";

export class StreamClient {
  /** Cursors of the events received, in order. */
  cursors = [];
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

  #read(text) {
    const lines = (this.#rest + text).split("\n");
    this.#rest = lines.pop();
    for (const line of lines) if (line.startsWith("id:")) this.cursors.push(line.slice(3).trim());
  }
}
