import { test } from "node:test";
import assert from "node:assert/strict";
import { Ws, socketUrl } from "../src/client/ws.js";
import { decodeFrame, encodeFrame } from "../src/client/frame.js";
import { fakeSockets, tick } from "./fake_ws.js";

// THE PAGE'S ONE SOCKET (waves §1.2): a call is the target's own verb, acked, then
// settled; a refusal at launch is the answer; watches are ref-counted and sent again
// on every reconnect; bytes ride the binary frame.

const ACK = { pid: 1, status: "accepted" };

test("call_resolves_on_the_matching_settle", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/canvas_root/ws", canvas: "canvas_root", socket: f.factory });
  const s = f.last();
  s.open();
  const a = ws.call("canvas_root", { type: "state" });
  const b = ws.call("term_1", { type: "status" });
  const calls = s.frames("call");
  assert.deepEqual(calls[0], { type: "call", target: "canvas_root", payload: { type: "state" }, id: calls[0]["id"] });
  assert.deepEqual(calls[1]["payload"], { type: "status" }, "every call is the target's own verb, its arguments beside it");
  // both acked, then settled out of order: each resolves with its own data
  s.push({ type: "reply", id: calls[0]["id"], data: ACK });
  s.push({ type: "reply", id: calls[1]["id"], data: ACK });
  s.push({ type: "event", payload: { type: "settle", re: calls[1]["id"], status: "ok", data: { jobs: [] } } });
  s.push({ type: "event", payload: { type: "settle", re: calls[0]["id"], status: "ok", data: { cells: [] } } });
  assert.deepEqual(await b, { jobs: [] });
  assert.deepEqual(await a, { cells: [] });
  ws.close();
});

// #1002: an exec agent's `status` and a scheduler's `list` are the leg's own verbs on the holder
test("status_and_schedules_are_plain_verbs_on_the_holder", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory });
  const s = f.last();
  s.open();
  const a = ws.status("box");
  const b = ws.schedules("timer");
  const calls = s.frames("call");
  assert.deepEqual(calls[0], { type: "call", target: "box", payload: { type: "status" }, id: calls[0]["id"] });
  assert.deepEqual(calls[1], { type: "call", target: "timer", payload: { type: "list" }, id: calls[1]["id"] });
  s.push({ type: "reply", id: calls[0]["id"], data: ACK });
  s.push({ type: "event", payload: { type: "settle", re: calls[0]["id"], status: "ok", data: { jobs: [] } } });
  const refusal = { error: "no line", reason: "unauthorized" };
  s.push({ type: "reply", id: calls[1]["id"], data: refusal });
  assert.deepEqual(await a, { jobs: [] });
  assert.deepEqual(await b, refusal, "a leg with no line on the scheduler: the refusal is the answer");
  // #1290: one job's full row, and the agent's monitors
  ws.status("box", 7);
  ws.monitors("box");
  const more = s.frames("call").slice(2);
  assert.deepEqual(more.map((c) => [c.target, c.payload]), [["box", { type: "status", job_id: 7 }], ["box", { type: "monitors" }]]);
  ws.close();
});

test("a_refusal_at_launch_resolves_as_data", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory });
  f.last().open();
  const p = ws.call("x", { type: "nope" });
  const id = f.last().frames("call")[0]["id"];
  const refusal = { error: "canvas_ws holds no line for nope on x", reason: "not_allowed" };
  f.last().push({ type: "reply", id, data: refusal });
  assert.deepEqual(await p, refusal, "no settle follows a refusal: the reply is the answer");
  // a call cut off by a drop resolves too, never hangs
  const q = ws.call("x", { type: "status" });
  f.last().drop();
  assert.equal(((await q))["reason"], "transport_error");
  ws.close();
});

// #1327: a call made while the page has no socket waits for the next one, over failed attempts too:
// it is never called cut off and then sent all the same
test("a_call_made_with_no_socket_waits_over_a_failed_attempt_and_goes_once", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory, retryMs: 0 });
  f.last().open();
  f.last().drop();
  let answer = null;
  const p = ws.call("chat", { type: "send", text: "do it" }).then((r) => (answer = r));
  const none = f.sockets.length;
  await tick(5);
  assert.equal(f.sockets.length, none + 1);
  f.last().drop(); // the kernel is still down
  await tick(5);
  assert.equal(answer, null, "not sent yet, so not refused");
  f.last().open();
  const sent = f.last().frames("call");
  assert.deepEqual(sent.map((c) => c.payload), [{ type: "send", text: "do it" }]);
  f.last().push({ type: "event", payload: { type: "settle", re: sent[0].id, status: "ok", data: { re: 4 } } });
  await p;
  assert.deepEqual(answer, { re: 4 });
  // the socket ended for good: what still waits never hangs
  f.last().drop();
  const q = ws.call("chat", { type: "stop" });
  ws.close();
  assert.equal((await q).reason, "transport_error");
});

test("watch_is_ref_counted_and_resent_on_reconnect", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory, retryMs: 0 });
  const s = f.last();
  s.open();
  const got = [];
  const off1 = ws.watch("a", (p) => got.push(["one", p]));
  const off2 = ws.watch("a", (p) => got.push(["two", p]));
  assert.equal(s.frames("watch").length, 1, "one watch frame for two listeners");
  s.push({ type: "event", src: "a", payload: { type: "output" } });
  assert.deepEqual(got, [["one", { type: "output" }], ["two", { type: "output" }]]);
  off1();
  assert.equal(s.frames("unwatch").length, 0, "a listener is left");
  off2();
  assert.deepEqual(s.frames("unwatch"), [{ type: "unwatch", src: "a" }]);
  // the opened canvas needs no frame: its emits come from the start
  const canvas = [];
  ws.onCanvas((p) => canvas.push(p));
  assert.equal(s.frames("watch").length, 1, "no watch frame for the canvas");
  s.push({ type: "event", src: "c", payload: { type: "frame" } });
  assert.deepEqual(canvas, [{ type: "frame" }]);
  // watched again, then the socket drops: the next socket watches it again
  ws.watch("b", () => {});
  let reopened = 0;
  ws.onOpen(() => reopened++);
  s.drop();
  await tick(5);
  const s2 = f.last();
  assert.notEqual(s2, s, "a new socket");
  s2.open();
  assert.deepEqual(s2.frames("watch"), [{ type: "watch", src: "b" }], "the live watch, resent; the ended one not");
  assert.equal(reopened, 1);
  ws.close();
});

test("binary_frames_round_trip", async () => {
  const bytes = new Uint8Array([0, 1, 2, 250]);
  const enc = encodeFrame({ type: "call", target: "t", payload: { type: "paste_image", data: bytes }, id: "c1" });
  assert.equal(enc.binary, true);
  const dec = decodeFrame(enc.data);
  assert.deepEqual([...((dec["payload"])["data"])], [0, 1, 2, 250]);
  assert.equal(((dec["payload"])["type"]), "paste_image");
  assert.throws(() => encodeFrame({ a: new Uint8Array(1), b: new Uint8Array(1) }), /ONE binary body/);
  // through the socket: a call with bytes goes binary, a settle with bytes comes back as bytes
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory });
  f.last().open();
  const p = ws.call("t", { type: "read_stream", path: "a.bin" });
  const id = f.last().frames("call")[0]["id"];
  f.last().push({ type: "event", payload: { type: "settle", re: id, status: "ok", data: { bytes: new Uint8Array([7, 8]), eof: true } } });
  const r = (await p);
  assert.deepEqual([...r.bytes], [7, 8]);
  assert.equal(r.eof, true);
  void ws.call("t", { type: "paste_image", data: bytes });
  assert.equal(f.last().binarySent, 1);
  ws.close();
});

test("the socket is the canvas's own leg", () => {
  assert.equal(socketUrl({ protocol: "http:", host: "127.0.0.1:8888" }, "canvas_root"), "ws://127.0.0.1:8888/canvas_root/ws");
  assert.equal(socketUrl({ protocol: "https:", host: "x.dev" }, "canvas_a"), "wss://x.dev/canvas_a/ws");
});

test("reflect_is_the_kernels_plain_reflect", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/canvas_root/ws", canvas: "canvas_root", socket: f.factory });
  const s = f.last();
  s.open();
  const p = ws.reflect("panel_1", { tree: true });
  const call = s.frames("call")[0];
  assert.deepEqual(call["payload"], { tree: true, type: "reflect" }, "the reflect verb itself, its flags beside it");
  assert.equal(call["target"], "panel_1");
  s.push({ type: "reply", id: call["id"], data: ACK });
  s.push({ type: "event", payload: { type: "settle", re: call["id"], status: "ok", data: { id: "panel_1", sentence: "a panel" } } });
  assert.deepEqual(await p, { id: "panel_1", sentence: "a panel" });
  // a flag can never turn it into another verb
  void ws.reflect("panel_1", { type: "delete_agent" });
  assert.equal((s.frames("call")[1]["payload"])["type"], "reflect");
  ws.close();
});

// #1227: the server dropped live events from an overflowing queue: the views read again
test("events_dropped_runs_the_open_listeners_like_a_reconnect", () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory });
  const s = f.last();
  s.open();
  let reread = 0;
  ws.onOpen(() => reread++);
  s.push({ type: "event", payload: { type: "events_dropped" } });
  assert.equal(reread, 1);
  s.push({ type: "event", payload: { type: "other" } });
  assert.equal(reread, 1, "any other srcless event does not");
  ws.close();
});

// #1517: a line that died with nobody closing the socket
test("a silent line is asked, and with no answer a new socket reads the state again", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory, retryMs: 1, quietMs: 30, patienceMs: 40 });
  let reads = 0;
  ws.onOpen(() => reads++);
  ws.watch("lead", () => {});
  const dead = f.last();
  dead.open();
  const waiting = ws.call("lead", { type: "history" });
  await tick(60);
  assert.equal(dead.frames("call").at(-1)["payload"]["type"], "presets", "it asked the canvas");
  await tick(80);
  const next = f.last();
  assert.notEqual(next, dead, "nothing came back: a new socket");
  assert.equal((await waiting)["reason"], "transport_error", "what the dead line carried is cut off, not left hanging");
  next.open();
  assert.equal(reads, 2, "the views read their state again");
  assert.deepEqual(next.frames("watch").map((w) => w["src"]), ["lead"]);
  // what the dead line still brings is old: not taken
  let old = 0;
  ws.watch("lead", () => old++);
  dead.push({ type: "event", src: "lead", payload: { type: "token" } });
  assert.equal(old, 0);
  ws.close();
});

test("a line that answers, however little it says, is kept; each one given up makes the page more patient", async () => {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory, retryMs: 1, quietMs: 30, patienceMs: 40 });
  const s = f.last();
  s.open();
  let answered = 0;
  const server = setInterval(() => {
    for (const c of s.frames("call").slice(answered)) {
      answered++;
      s.push({ type: "reply", id: c["id"], data: { error: "no line", reason: "unauthorized" } });
    }
  }, 5);
  await tick(250);
  clearInterval(server);
  assert.equal(f.sockets.length, 1, "a refusal is an answer too");
  assert.ok(answered >= 2, "it went on asking");
  assert.equal(ws.patience, 40);
  await tick(150);
  assert.ok(f.sockets.length >= 2 && ws.patience > 40);
  ws.close();
});
