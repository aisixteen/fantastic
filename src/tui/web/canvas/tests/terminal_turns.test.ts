import { test } from "node:test";
import assert from "node:assert/strict";
import { Ws } from "../src/client/ws.ts";
import { cutOff, turns } from "../src/bundles/terminal_view/turns.ts";
import type { Started, Turns } from "../src/bundles/terminal_view/turns.ts";
import { fakeSockets, tick } from "./fake_ws.ts";
import type { FakeSocket } from "./fake_ws.ts";

// A ▶ PRESS IN THE RECONNECT WINDOW (#1108): the host restarts, the page's socket comes
// back and the terminal attaches again; a ▶ pressed then is kept. The cell here is the
// view's own sequence on the page's real socket client (`Ws` over a fake socket): attach
// = `status` (the live job, else STOPPED), ▶ = `start` — bound through `turns`.

const AGENT = "term_1";

function cell(ws: Ws): { t: Turns; state(): { jobId: number | undefined; stopped: boolean } } {
  let jobId: number | undefined;
  let stopped = false;
  const t = turns({
    attach: async () => {
      jobId = undefined;
      const st = (await ws.call(AGENT, { type: "status" })) as { jobs?: Array<{ job_id: number; status: string }> } | null;
      const live = (st?.jobs ?? []).find((j) => j.status === "running");
      jobId = live?.job_id;
      stopped = live === undefined;
    },
    start: async (): Promise<Started> => {
      const r = (await ws.call(AGENT, { type: "start" })) as { job_id?: number } | null;
      if (typeof r?.job_id !== "number") return cutOff(r) ? "cut" : "refused";
      jobId = r.job_id;
      stopped = false;
      return "started";
    },
    running: () => jobId !== undefined,
  });
  return { t, state: () => ({ jobId, stopped }) };
}

/** The web_calls `s` carried, by their method. */
const methods = (s: FakeSocket): string[] => s.frames("call").map((f) => String(((f["payload"] as Record<string, unknown>)["payload"] as Record<string, unknown>)["type"]));

/** The server answers the call `s` carried `i`-th (a turn sends its call a microtask on). */
async function answer(s: FakeSocket, i: number, data: unknown): Promise<void> {
  await tick();
  s.push({ type: "reply", id: s.frames("call")[i]!["id"], data });
}

/** A page whose terminal attached STOPPED (the host restarted, no job), re-attaching on every reconnect. */
async function stoppedCell(): Promise<{ f: ReturnType<typeof fakeSockets>; ws: Ws; c: ReturnType<typeof cell> }> {
  const f = fakeSockets();
  const ws = new Ws({ url: "ws://h/c/ws", canvas: "c", socket: f.factory, retryMs: 1 });
  f.last().open();
  const c = cell(ws);
  const first = c.t.attach(false);
  await answer(f.last(), 0, { jobs: [] });
  await first;
  assert.deepEqual(c.state(), { jobId: undefined, stopped: true }, "attached STOPPED: the ▶ is shown");
  ws.onOpen(() => void c.t.attach(true));
  return { f, ws, c };
}

test("a ▶ pressed while the re-attach asks `status` starts after it: the attach's 'no job' cannot cover the started job (#1108)", async () => {
  const { f, ws, c } = await stoppedCell();
  f.last().drop();
  await tick(5);
  const s = f.last();
  s.open(); // the socket is back: the cell attaches again
  await tick();
  assert.deepEqual(methods(s), ["status"]);
  const pressed = c.t.press(false);
  await tick();
  assert.deepEqual(methods(s), ["status"], "the press waits for the attach");
  await answer(s, 0, { jobs: [] });
  await tick();
  assert.deepEqual(methods(s), ["status", "start"], "then the press starts the program");
  await answer(s, 1, { job_id: 7 });
  await pressed;
  assert.deepEqual(c.state(), { jobId: 7, stopped: false }, "the press is kept: the job runs, the ▶ is gone");
  ws.close();
});

test("a ▶ pressed while the socket is down goes out on the new socket, and the re-attach joins the job it started (#1108)", async () => {
  const { f, ws, c } = await stoppedCell();
  f.last().drop();
  const pressed = c.t.press(false); // in the window: no socket
  await tick(5);
  const s = f.last();
  s.open();
  await tick();
  assert.deepEqual(methods(s), ["start"], "the press goes first; the re-attach waits for it");
  await answer(s, 0, { job_id: 8 });
  await pressed;
  await tick();
  assert.deepEqual(methods(s), ["start", "status"]);
  await answer(s, 1, { jobs: [{ job_id: 8, status: "running" }] });
  await tick();
  assert.deepEqual(c.state(), { jobId: 8, stopped: false }, "joined, not STOPPED again");
  ws.close();
});

test("a ▶ the dropping socket cut off is pressed again once the cell is attached on the new socket (#1108)", async () => {
  const { f, ws, c } = await stoppedCell();
  const old = f.last();
  const pressed = c.t.press(false);
  await tick();
  assert.deepEqual(methods(old), ["status", "start"]);
  old.drop(); // the host went down before it answered
  await pressed;
  assert.deepEqual(c.state(), { jobId: undefined, stopped: true });
  await tick(5);
  const s = f.last();
  s.open();
  await answer(s, 0, { jobs: [] });
  await tick();
  assert.deepEqual(methods(s), ["status", "start"], "no job on the host: the press goes again");
  await answer(s, 1, { job_id: 9 });
  await tick();
  assert.deepEqual(c.state(), { jobId: 9, stopped: false });
  ws.close();
});

test("a cut-off ▶ whose start did reach the host is not pressed twice: the re-attach finds the job (#1108)", async () => {
  const { f, ws, c } = await stoppedCell();
  const pressed = c.t.press(false);
  await tick();
  f.last().drop();
  await pressed;
  await tick(5);
  const s = f.last();
  s.open();
  await answer(s, 0, { jobs: [{ job_id: 10, status: "running" }] });
  await tick();
  assert.deepEqual(methods(s), ["status"], "no second start");
  assert.deepEqual(c.state(), { jobId: 10, stopped: false });
  ws.close();
});

test("a refused ▶ is not pressed again (only a cut one is)", async () => {
  const { f, ws, c } = await stoppedCell();
  const pressed = c.t.press(false);
  await answer(f.last(), 1, { error: "no line", reason: "unauthorized" });
  await pressed;
  f.last().drop();
  await tick(5);
  const s = f.last();
  s.open();
  await answer(s, 0, { jobs: [] });
  await tick();
  assert.deepEqual(methods(s), ["status"]);
  assert.deepEqual(c.state(), { jobId: undefined, stopped: true });
  ws.close();
});
