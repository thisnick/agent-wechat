// A TCP proxy between the hub and the upstream simulator that can cut the
// connection, for the soak's dropped-connection checks.
import { createServer, connect } from "node:net";

export class FlakyProxy {
  /** Connections the hub has made. */
  attempts = 0;
  #mode = "pass";
  #dropNext = 0;
  #sockets = new Set();
  #server;

  constructor(target) {
    const [host, port] = target.split(":");
    this.#server = createServer((client) => this.#accept(client, host, Number(port)));
  }

  async listen() {
    await new Promise((resolve, reject) => {
      this.#server.once("error", reject);
      this.#server.listen(0, "127.0.0.1", resolve);
    });
    this.address = `127.0.0.1:${this.#server.address().port}`;
    return this;
  }

  /** Cuts every connection, and each new one at once, until `restore`. */
  cut() {
    this.#mode = "cut";
    for (const socket of this.#sockets) socket.destroy();
  }

  /** Accepts connections but never answers, until `restore`. */
  stall() {
    this.#mode = "stall";
  }

  restore() {
    this.#mode = "pass";
    this.#dropNext = 0;
    // What was stalled was never sent on, so it can't be answered now.
    for (const socket of this.#sockets) if (socket.stalled) socket.destroy();
  }

  /** Cuts the next `count` connections as their reply starts to arrive. */
  dropReplies(count) {
    this.#dropNext = count;
  }

  close() {
    for (const socket of this.#sockets) socket.destroy();
    return new Promise((resolve) => this.#server.close(resolve));
  }

  #accept(client, host, port) {
    this.attempts += 1;
    this.#track(client);
    if (this.#mode === "cut") return client.destroy();
    if (this.#mode === "stall") {
      client.stalled = true;
      return client.resume();
    }
    const upstream = connect(port, host);
    this.#track(upstream);
    client.pipe(upstream);
    upstream.on("data", (chunk) => {
      if (this.#dropNext > 0) {
        this.#dropNext -= 1;
        client.destroy();
        upstream.destroy();
        return;
      }
      client.write(chunk);
    });
    // Ending, not destroying, lets the last of a reply through.
    upstream.once("close", () => client.end());
    client.once("close", () => upstream.destroy());
  }

  #track(socket) {
    this.#sockets.add(socket);
    // A cut connection reports an error on the other side; that's the point.
    socket.on("error", () => {});
    socket.once("close", () => this.#sockets.delete(socket));
  }
}
