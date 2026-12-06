// THE WIRE CODEC of the page's socket (moved from the deleted ts kernel's
// `transport/frame.ts`). Two formats, chosen by content:
//
//   text:   JSON (no bytes anywhere in the envelope)
//   binary: [4-byte BE uint32 headLen | JSON head | raw body]
//           the head has the bytes value nulled and `_binary_path` naming where
//           it lived
//
// `_binary_path` is a JSON ARRAY of steps from the envelope root: a STRING step is
// an object key, taken literally (a key may hold `.`); an INTEGER step is a list
// index. `["payload", "payload", "data"]`, `["data", "items", 0, "data"]`. The
// server's `decode_binary_frame` / `send_envelope` speak the same shape.
//
// ONE binary body per frame: an envelope holding more is refused (`FrameError`),
// naming each path, never sent corrupted.

/** An on-wire envelope. May carry one binary blob (ArrayBuffer / typed array). */
export type Envelope = { [key: string]: unknown };

export type EncodedFrame = { data: string; binary: false } | { data: ArrayBuffer; binary: true };

/** One step of a `_binary_path`: an object key or a list index. */
export type BinaryPathStep = string | number;

/** An envelope the wire cannot carry, named. */
export class FrameError extends Error {}

const isBinary = (v: unknown): v is ArrayBuffer | ArrayBufferView => v instanceof ArrayBuffer || ArrayBuffer.isView(v);

/** Every binary value's path in `obj`, depth-first. */
export function binaryPaths(obj: unknown, prefix: BinaryPathStep[] = []): BinaryPathStep[][] {
  if (isBinary(obj)) return [prefix];
  const out: BinaryPathStep[][] = [];
  if (Array.isArray(obj)) obj.forEach((v, i) => out.push(...binaryPaths(v, [...prefix, i])));
  else if (obj !== null && typeof obj === "object") {
    for (const k of Object.keys(obj)) out.push(...binaryPaths((obj as Record<string, unknown>)[k], [...prefix, k]));
  }
  return out;
}

function valueAt(obj: unknown, path: BinaryPathStep[]): unknown {
  let cur: unknown = obj;
  for (const s of path) cur = (cur as Record<string | number, unknown>)[s];
  return cur;
}

/** A deep copy where the value at `path` is null (everything else as JSON would carry it). */
function nulledAt(obj: unknown, path: BinaryPathStep[]): unknown {
  if (path.length === 0) return null;
  const [head, ...rest] = path as [BinaryPathStep, ...BinaryPathStep[]];
  if (Array.isArray(obj)) return obj.map((v, i) => (i === head ? nulledAt(v, rest) : v));
  const out: Record<string, unknown> = {};
  for (const k of Object.keys(obj as object)) out[k] = k === head ? nulledAt((obj as Record<string, unknown>)[k], rest) : (obj as Record<string, unknown>)[k];
  return out;
}

function toArrayBuffer(v: ArrayBuffer | ArrayBufferView): ArrayBuffer {
  if (v instanceof ArrayBuffer) return v;
  return v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength) as ArrayBuffer;
}

/** Text for an envelope with no bytes; the binary layout for one with exactly one body. */
export function encodeFrame(envelope: Envelope): EncodedFrame {
  const paths = binaryPaths(envelope);
  if (paths.length === 0) return { data: JSON.stringify(envelope), binary: false };
  if (paths.length > 1) {
    throw new FrameError(`a frame carries ONE binary body — this one holds ${paths.length}, at ${paths.map((p) => JSON.stringify(p)).join(", ")}`);
  }
  const path = paths[0]!;
  const body = toArrayBuffer(valueAt(envelope, path) as ArrayBuffer | ArrayBufferView);
  const head = nulledAt(envelope, path) as Record<string, unknown>;
  head["_binary_path"] = path;
  const headBytes = new TextEncoder().encode(JSON.stringify(head));
  const frame = new ArrayBuffer(4 + headBytes.length + body.byteLength);
  new DataView(frame).setUint32(0, headBytes.length, false);
  new Uint8Array(frame, 4, headBytes.length).set(headBytes);
  new Uint8Array(frame, 4 + headBytes.length).set(new Uint8Array(body));
  return { data: frame, binary: true };
}

/** Put `value` at `path`, every step checked (the path comes off the wire). */
function setPath(obj: Record<string, unknown>, path: unknown, value: unknown): void {
  if (!Array.isArray(path) || path.length === 0) throw new Error("not a non-empty list of steps");
  let cur: unknown = obj;
  for (let n = 0; n < path.length; n++) {
    const step: unknown = path[n];
    const last = n === path.length - 1;
    if (Array.isArray(cur)) {
      if (typeof step !== "number" || !Number.isInteger(step) || step < 0 || step >= cur.length) throw new Error(`step ${JSON.stringify(step)} is not an index of a list of ${cur.length}`);
      if (last) cur[step] = value;
      else cur = cur[step];
    } else if (cur !== null && typeof cur === "object") {
      if (typeof step !== "string") throw new Error(`step ${JSON.stringify(step)} at an object is not a string key`);
      if (last) Object.defineProperty(cur, step, { value, writable: true, enumerable: true, configurable: true });
      else if (Object.hasOwn(cur, step)) cur = (cur as Record<string, unknown>)[step];
      else throw new Error(`no key ${JSON.stringify(step)}`);
    } else throw new Error(`step ${JSON.stringify(step)} goes into a scalar`);
  }
}

/** A frame back into its envelope. Every malformed frame throws an `Error` naming why. */
export function decodeFrame(data: string | ArrayBuffer): Envelope {
  if (typeof data === "string") {
    try {
      return JSON.parse(data) as Envelope;
    } catch (e) {
      throw new Error(`bad text frame: ${(e as Error).message}`);
    }
  }
  if (data.byteLength < 4) throw new Error(`binary frame shorter than its 4-byte header (${data.byteLength}B)`);
  const headLen = new DataView(data).getUint32(0, false);
  if (4 + headLen > data.byteLength) throw new Error(`binary frame header claims ${headLen}B but only ${data.byteLength - 4}B follow`);
  let head: unknown;
  try {
    head = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array(data, 4, headLen)));
  } catch (e) {
    throw new Error(`bad binary frame header: ${(e as Error).message}`);
  }
  if (head === null || typeof head !== "object" || Array.isArray(head)) throw new Error("binary frame header is not an object");
  const obj = head as Record<string, unknown>;
  const path = obj["_binary_path"];
  delete obj["_binary_path"];
  if (path !== undefined && path !== null) {
    try {
      setPath(obj, path, new Uint8Array(data.slice(4 + headLen)));
    } catch (e) {
      throw new Error(`bad _binary_path ${JSON.stringify(path)}: ${(e as Error).message}`);
    }
  }
  return obj;
}
