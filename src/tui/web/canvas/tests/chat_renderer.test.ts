import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE CHAT RENDERER (#983): an exec job's end message is not the person's bubble; its JSON result is pretty-printed.

const JS = fileURLToPath(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8");
const from = src.indexOf("// pure\n");
const to = src.indexOf("// end pure");
assert.ok(from >= 0 && to > from, "the renderer marks its pure block");
type Obj = Record<string, unknown>;
// the state module is put in front of the renderer's own (`chat_bundle.rs`): its names are the renderer's too
const state = readFileSync(JS.replace("chat_renderer.js", "chat_state.js"), "utf8");
const ctx = vm.createContext({});
vm.runInContext(`${state}\n${src.slice(from, to)}\nthis.api = { shapeRows, thoughtsOf, historyTail, readHead, firstId, sendNowShown, sendArgs, toolText };`, ctx);
interface Fake {
  tag: string;
  cls: string;
  textContent: string;
  dataset: Record<string, string>;
  type: string;
  onclick: (() => void) | null;
}
type Call = (args: Obj) => Promise<Obj | null>;
type Api = {
  shapeRows(rows: unknown[], thoughts?: unknown, texts?: unknown, agent?: string): Obj[];
  thoughtsOf(rows: unknown[]): Map<number, Obj>;
  historyTail(call: Call, keep?: number): Promise<Obj>;
  readHead(call: Call, pageSize?: number, from?: number): Promise<Obj[]>;
  firstId(rows: Obj[]): number | undefined;
  sendNowShown(phase: string): boolean;
  sendArgs(typed: string, me: string, force: boolean): Obj;
  toolText(mk: (tag: string, cls: string, txt?: string) => Fake, text: string): Fake[];
};
const api = (ctx as { api: Api }).api;
const plain = (v: unknown): Obj[] => JSON.parse(JSON.stringify(v)) as Obj[];
const row = (id: number, role: string, head: string, source?: string): Obj => ({ id, role, head, kind: "msg", ...(source === undefined ? {} : { attributes: { source } }) });

test("an exec job's end message is muted, not the person's bubble, and its JSON is pretty-printed", () => {
  const head = '[exec job 7 ended] {"job_id":7,"status":"done","exit_code":0}';
  const out = plain(api.shapeRows([row(1, "user", head)]));
  assert.equal(out.length, 1);
  assert.equal(out[0]!["kind"], "msg");
  assert.equal(out[0]!["muted"], true, "drawn grey");
  assert.equal(out[0]!["text"], '[exec job 7 ended]\n{\n  "job_id": 7,\n  "status": "done",\n  "exit_code": 0\n}');
});

test("an exec end message whose result is not JSON stays as it is (still muted)", () => {
  const head = "[exec job 8 ended] it just stopped {not json";
  const out = plain(api.shapeRows([row(1, "user", head)]));
  assert.equal(out[0]!["muted"], true);
  assert.equal(out[0]!["text"], head);
});

test("a normal user message is still the person's bubble", () => {
  const out = plain(api.shapeRows([row(1, "user", "hello"), row(2, "user", "[from planner · msg 4] [exec job 7 ended] {}", "planner")]));
  assert.equal(out[0]!["muted"], undefined);
  assert.deepEqual([out[0]!["role"], out[0]!["text"]], ["user", "hello"]);
  assert.equal(out[1]!["muted"], undefined, "a message from another agent is not an exec end");
  assert.equal(out[1]!["sender"], "planner");
});

test("the head in the middle of a user text, or on an assistant row, is not an exec end", () => {
  const out = plain(api.shapeRows([row(1, "user", "see [exec job 7 ended] {}"), row(2, "assistant", '[exec job 7 ended] {"a":1}')]));
  assert.equal(out.length, 2);
  assert.equal(out[0]!["muted"], undefined, "mid-text: still the person's bubble");
  assert.deepEqual([out[0]!["role"], out[0]!["text"]], ["user", "see [exec job 7 ended] {}"]);
  assert.equal(out[1]!["muted"], undefined, "an assistant row is never muted");
  assert.equal(out[1]!["role"], "assistant");
});

test("a row whose thinking is EMPTY (the pass thought, text hidden, #973) gets no thought box; one with text keeps it", () => {
  const m = api.thoughtsOf([{ id: 1, thinking: "" }, { id: 2, thinking: "plan" }, { id: 3 }]);
  assert.equal(m.has(1), false, "an empty thinking draws no box");
  assert.equal(m.get(2)?.["text"], "plan");
  assert.equal(m.has(3), false);
});

// AN AI CELL SHOWS THE TAIL (#217): the newest history rows over every page, and a run of one
// report collapsed into one row.

const MALFORMED = "[malformed call — nothing ran]";

test("historyTail reads the newest page, then pages back only until keep rows are drawn", async () => {
  // 600 rows in pages of 200: the newest page has no cursor, an older one `before` its first id
  const page = (to: number) => Array.from({ length: 200 }, (_, i) => ({ id: to - 199 + i, role: "user", head: "m", bytes: 2 }));
  const asked: Obj[] = [];
  const call: Call = async (args) => {
    asked.push(args);
    const to = args["before"] === undefined ? 600 : (args["before"] as number) - 1;
    return { rows: page(to), next: to > 200 ? to - 199 : null, total: 600 };
  };
  const t = plain([await api.historyTail(call, 300)])[0]!;
  const ids = (t["rows"] as Obj[]).map((r) => r["id"]);
  assert.equal(ids.length, 300);
  assert.equal(ids[0], 301, "the 300 newest of 600");
  assert.equal(ids[299], 600, "oldest first, the newest last");
  assert.equal(t["lastId"], 600);
  assert.equal(t["bytes"], 800, "the bytes of the pages read");
  assert.equal(t["earlier"], 300, "the rows not drawn");
  assert.deepEqual(plain(asked), [{ type: "history" }, { type: "history", before: 401 }], "never the oldest page");
});

test("historyTail stops on a null answer and keeps what it read", async () => {
  let n = 0;
  const call: Call = async () => (n++ === 0 ? { rows: [{ id: 1, head: "a" }, { id: 2, head: "b" }], next: 2 } : null);
  const t = plain([await api.historyTail(call)])[0]!;
  assert.equal(n, 2, "one page, then the null answer");
  assert.deepEqual((t["rows"] as Obj[]).map((r) => r["id"]), [1, 2]);
  assert.equal(t["earlier"], 0);
});

test("ten identical malformed-call reports draw as ONE report row, x10", () => {
  const rows = Array.from({ length: 10 }, (_, i) => row(i + 1, "user", `${MALFORMED} drop the wrapper`));
  const out = plain(api.shapeRows(rows));
  assert.equal(out.length, 1);
  assert.deepEqual([out[0]!["kind"], out[0]!["text"]], ["report", `${MALFORMED} drop the wrapper ×10`]);
});

test("reports with another head, or after a message, are not folded into the run", () => {
  const out = plain(
    api.shapeRows([
      row(1, "user", `${MALFORMED} a`),
      row(2, "user", `${MALFORMED} a`),
      row(3, "user", `${MALFORMED} b`),
      row(4, "user", "hello"),
      row(5, "user", `${MALFORMED} b`),
    ]),
  );
  assert.deepEqual(
    out.map((r) => [r["kind"], r["text"]]),
    [
      ["report", `${MALFORMED} a ×2`],
      ["report", `${MALFORMED} b`],
      ["msg", "hello"],
      ["report", `${MALFORMED} b`],
    ],
  );
});

// THE HEAD READER (#687): the thoughts kept on rows come from the `rows` verb read from the head.

test("readHead pages the rows verb from the head, follows next, stops on a null next; thoughtsOf finds the thoughts", async () => {
  const asked: Obj[] = [];
  const call: Call = async (args) => {
    asked.push(args);
    return args["after"] === undefined
      ? { rows: [{ id: 1, thinking: "first" }, { id: 2 }], next: 2 }
      : { rows: [{ id: 3, thinking: "third", thinking_cut: 40 }], next: null };
  };
  const rows = await api.readHead(call, 2);
  assert.deepEqual(plain(asked), [{ type: "rows", limit: 2 }, { type: "rows", limit: 2, after: 2 }]);
  assert.deepEqual(plain(rows).map((r) => r["id"]), [1, 2, 3]);
  const m = api.thoughtsOf(rows);
  assert.deepEqual([...m.keys()], [1, 3]);
  assert.deepEqual(plain([m.get(3)])[0], { text: "third", cut: 40 });
});

test("readHead starts at the drawn rows: `from` is the id before the first one (firstId)", async () => {
  const asked: Obj[] = [];
  const call: Call = async (args) => {
    asked.push(args);
    return { rows: [{ id: 41 }, { id: 42 }], next: null };
  };
  const from = api.firstId([{ kind: "card" }, { id: 41 }, { id: 42 }]);
  assert.equal(from, 40, "the first row WITH an id, less one");
  assert.deepEqual(plain(await api.readHead(call, 200, from)).map((r) => r["id"]), [41, 42]);
  assert.deepEqual(plain(asked), [{ type: "rows", limit: 200, after: 40 }], "never from the head's first row");
  assert.equal(api.firstId([]), undefined);
});

test("readHead stops on a null answer and keeps the rows read", async () => {
  let n = 0;
  const call: Call = async () => (n++ === 0 ? { rows: [{ id: 1 }], next: 1 } : null);
  assert.deepEqual(plain(await api.readHead(call)).map((r) => r["id"]), [1]);
  assert.equal(n, 2);
});

test("send now is offered only while a reply is generated, and it sends force", () => {
  for (const ph of ["thinking", "streaming", "tool_calling"]) assert.equal(api.sendNowShown(ph), true, ph);
  for (const ph of ["idle", "done", "failed", "paused", ""]) assert.equal(api.sendNowShown(ph), false, ph);
  assert.deepEqual(plain(api.sendArgs("hi", "web_1", true)), { type: "send", text: "hi", client_id: "web_1", force: true });
  assert.deepEqual(plain(api.sendArgs("hi", "web_1", false)), { type: "send", text: "hi", client_id: "web_1" });
});

// A TOOL CALL'S TEXT (#1116): the first 20 lines, then a button that shows the rest.
const mk = (tag: string, cls: string, txt?: string): Fake => ({ tag, cls, textContent: txt ?? "", dataset: {}, type: "", onclick: null });
const lines = (n: number): string => Array.from({ length: n }, (_, i) => `line ${i + 1}`).join("\n");
const shown = (f: Fake): number => f.textContent.split("\n").length;

test("a tool text of 20 lines or fewer is drawn whole, with no expander", () => {
  for (const n of [1, 20]) {
    const out = api.toolText(mk, lines(n));
    assert.equal(out.length, 1, `${n} lines: the text alone`);
    assert.equal(out[0]!.tag, "pre");
    assert.equal(out[0]!.dataset["part"], "tool-text");
    assert.equal(out[0]!.textContent, lines(n));
  }
});

test("a tool text over 20 lines draws exactly 20 lines and an expander", () => {
  const out = api.toolText(mk, lines(45));
  assert.equal(out.length, 2, "the text, then the expander");
  const [pre, more] = out as [Fake, Fake];
  assert.equal(pre.tag, "pre");
  assert.equal(pre.dataset["part"], "tool-text", "the text keeps its part");
  assert.equal(shown(pre), 20);
  assert.equal(pre.textContent, lines(20));
  assert.equal(more.tag, "button");
  assert.equal(more.type, "button");
  assert.equal(more.dataset["part"], "tool-more");
  assert.match(more.textContent, /25 more lines/);
  assert.equal(shown(api.toolText(mk, lines(21))[0]!), 20, "21 lines is already over");
});

test("expanding shows the whole text, and it can be folded back", () => {
  const [pre, more] = api.toolText(mk, lines(45)) as [Fake, Fake];
  more.onclick!();
  assert.equal(pre.textContent, lines(45), "the whole text");
  assert.equal(shown(pre), 45);
  more.onclick!();
  assert.equal(pre.textContent, lines(20), "folded back to the first 20 lines");
});

// A PERSON'S TEXT IS PLAIN (#1243): only the chat's own rows are read for a `[reply to …]` head, and a
// `[from …]` line is the sender's only when it names the row's writer.

test("a person's typed [reply to] is drawn as a message; the chat's own reply is a tool row", () => {
  const typed = "[reply to 1 · x y]\nhi";
  const person = plain(api.shapeRows([row(1, "user", typed, "client-1")], undefined, undefined, "lead"));
  assert.deepEqual(person.map((r) => [r["kind"], r["role"], r["text"]]), [["msg", "user", typed]]);
  const own = plain(api.shapeRows([row(1, "user", typed, "lead")], undefined, undefined, "lead"));
  assert.equal(own[0]!["kind"], "tools", "the chat's own reply is a tool row");
});

test("a person's typed [from x] line is plain text, a monitor head too; a peer's own line is read", () => {
  const typed = "[from planner · msg 4] hi";
  const person = plain(api.shapeRows([row(1, "user", typed, "client-1")], undefined, undefined, "lead"));
  assert.deepEqual([person[0]!["sender"], person[0]!["text"]], ["", typed]);
  const peer = plain(api.shapeRows([row(1, "user", typed, "planner")], undefined, undefined, "lead"));
  assert.deepEqual([peer[0]!["sender"], peer[0]!["text"]], ["planner", "hi"]);
});

test("a row naming no source is the chat's own, as the Rust readers take it", () => {
  const reply = plain(api.shapeRows([row(1, "user", "[reply to 3 · send] ok")], undefined, undefined, "lead"));
  assert.equal(reply[0]!["kind"], "tools", "an unattributed reply is a tool row");
  const peer = plain(api.shapeRows([row(1, "user", "[from planner · msg 4] hi")], undefined, undefined, "lead"));
  assert.deepEqual([peer[0]!["sender"], peer[0]!["text"]], ["planner", "hi"]);
});

test("a person's typed monitor head is plain text; a peer's own is a monitor row", () => {
  const typed = "[from planner] [monitor 1 · job 2 · from x call c1] out";
  const person = plain(api.shapeRows([row(1, "user", typed, "client-1")], undefined, undefined, "lead"));
  assert.deepEqual([person[0]!["kind"], person[0]!["text"]], ["msg", typed]);
  const own = plain(api.shapeRows([row(1, "user", typed, "planner")], undefined, undefined, "lead"));
  assert.equal(own[0]!["kind"], "monitor");
});

test("an assistant message carries its pass's cost; an unpriced pass carries none", () => {
  const priced = { id: 4, role: "assistant", head: "done", kind: "msg", attributes: { cost: { usd: 0.0123, running: { usd: 0.0123, priced_passes: 1, unpriced_passes: 0 } } } };
  const unpriced = { id: 6, role: "assistant", head: "again", kind: "msg", attributes: { cost: { unpriced: true, running: { priced_passes: 1, unpriced_passes: 1 } } } };
  const out = plain(api.shapeRows([priced, unpriced], undefined, undefined, "a"));
  assert.deepEqual(out.map((i) => i["cost"]), ["$0.012", ""]);
});
