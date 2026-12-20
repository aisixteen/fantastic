import { decodeFrame, encodeFrame } from "../src/client/frame.js";

// A FAKE SOCKET for the thin client's tests: the client's frames are recorded (decoded),
// and the test plays the server — `open`, `push` a frame, `drop` the socket. Every
// socket the client opens (each reconnect) is a new one in `sockets`.

export class FakeSocket {
  binaryType = "blob";
  readyState = 0;
  url;
  /** what the client sent, decoded */
  sent = [];
  /** how many of them went as binary frames */
  binarySent = 0;
  onopen = null;
  onclose = null;
  onerror = null;
  onmessage = null;

  constructor(url) {
    this.url = url;
  }

  send(data) {
    if (this.readyState !== 1) throw new Error("send on a socket that is not open");
    if (typeof data !== "string") this.binarySent++;
    this.sent.push(decodeFrame(data));
  }

  close() {
    this.drop();
  }

  /** The server accepts the socket. */
  open() {
    this.readyState = 1;
    this.onopen?.({});
  }

  /** The server sends `env` (binary when it carries bytes). */
  push(env) {
    this.onmessage?.({ data: encodeFrame(env).data });
  }

  /** The socket drops. */
  drop() {
    if (this.readyState === 3) return;
    this.readyState = 3;
    this.onclose?.({});
  }

  /** The frames of one `type` sent so far. */
  frames(type) {
    return this.sent.filter((f) => f["type"] === type);
  }
}

/** A factory that keeps every socket it made. */
export function fakeSockets() {
  const sockets = [];
  return {
    factory: (url) => {
      const s = new FakeSocket(url);
      sockets.push(s);
      return s;
    },
    sockets,
    last: () => sockets[sockets.length - 1],
  };
}

/** Let queued timers and microtasks run. */
export const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
