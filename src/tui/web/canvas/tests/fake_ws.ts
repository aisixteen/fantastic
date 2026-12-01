import type { SocketFactory, SocketLike } from "../src/client/ws.ts";
import { decodeFrame, encodeFrame } from "../src/client/frame.ts";

// A FAKE SOCKET for the thin client's tests: the client's frames are recorded (decoded),
// and the test plays the server — `open`, `push` a frame, `drop` the socket. Every
// socket the client opens (each reconnect) is a new one in `sockets`.

export class FakeSocket implements SocketLike {
  binaryType = "blob";
  readyState = 0;
  readonly url: string;
  /** what the client sent, decoded */
  readonly sent: Array<Record<string, unknown>> = [];
  /** how many of them went as binary frames */
  binarySent = 0;
  onopen: ((e: unknown) => void) | null = null;
  onclose: ((e: unknown) => void) | null = null;
  onerror: ((e: unknown) => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;

  constructor(url: string) {
    this.url = url;
  }

  send(data: string | ArrayBuffer): void {
    if (this.readyState !== 1) throw new Error("send on a socket that is not open");
    if (typeof data !== "string") this.binarySent++;
    this.sent.push(decodeFrame(data));
  }

  close(): void {
    this.drop();
  }

  /** The server accepts the socket. */
  open(): void {
    this.readyState = 1;
    this.onopen?.({});
  }

  /** The server sends `env` (binary when it carries bytes). */
  push(env: Record<string, unknown>): void {
    this.onmessage?.({ data: encodeFrame(env).data });
  }

  /** The socket drops. */
  drop(): void {
    if (this.readyState === 3) return;
    this.readyState = 3;
    this.onclose?.({});
  }

  /** The frames of one `type` sent so far. */
  frames(type: string): Array<Record<string, unknown>> {
    return this.sent.filter((f) => f["type"] === type);
  }
}

/** A factory that keeps every socket it made. */
export function fakeSockets(): { factory: SocketFactory; sockets: FakeSocket[]; last(): FakeSocket } {
  const sockets: FakeSocket[] = [];
  return {
    factory: (url) => {
      const s = new FakeSocket(url);
      sockets.push(s);
      return s;
    },
    sockets,
    last: () => sockets[sockets.length - 1]!,
  };
}

/** Let queued timers and microtasks run. */
export const tick = (ms = 0): Promise<void> => new Promise((r) => setTimeout(r, ms));
