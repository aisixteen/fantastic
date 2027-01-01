import { test } from "node:test";
import assert from "node:assert/strict";
import * as chatState from "../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_state.js";
import * as renderer from "../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js";
import { fakeAgent, fakeClock, fakeKernel, flush } from "./testkit.js";

// THE CHAT RENDERER (#983): an exec job's end message is not the person's bubble; its JSON result is pretty-printed.

// the shaping functions; an assistant row's cost is chat_state's `passCost`, as the view-model hands it
const api = { ...renderer, shapeRows: (rows, thoughts, texts, agent) => renderer.shapeRows(rows, thoughts, texts, agent, chatState.passCost) };
const plain = (v) => JSON.parse(JSON.stringify(v));
const row = (id, role, head, source) => ({ id, role, head, kind: "msg", ...(source === undefined ? {} : { attributes: { source } }) });

test("an exec job's end message is muted, not the person's bubble, and its JSON is pretty-printed", () => {
  const head = '[exec job 7 ended] {"job_id":7,"status":"done","exit_code":0}';
  const out = plain(api.shapeRows([row(1, "user", head)]));
  assert.equal(out.length, 1);
  assert.equal(out[0]["kind"], "msg");
  assert.equal(out[0]["muted"], true, "drawn grey");
  assert.equal(out[0]["text"], '[exec job 7 ended]\n{\n  "job_id": 7,\n  "status": "done",\n  "exit_code": 0\n}');
});

test("an exec end message whose result is not JSON stays as it is (still muted)", () => {
  const head = "[exec job 8 ended] it just stopped {not json";
  const out = plain(api.shapeRows([row(1, "user", head)]));
  assert.equal(out[0]["muted"], true);
  assert.equal(out[0]["text"], head);
});

test("a normal user message is still the person's bubble", () => {
  const out = plain(api.shapeRows([row(1, "user", "hello"), row(2, "user", "[from planner · msg 4] [exec job 7 ended] {}", "planner")]));
  assert.equal(out[0]["muted"], undefined);
  assert.deepEqual([out[0]["role"], out[0]["text"]], ["user", "hello"]);
  assert.equal(out[1]["muted"], undefined, "a message from another agent is not an exec end");
  assert.equal(out[1]["sender"], "planner");
});

test("the head in the middle of a user text, or on an assistant row, is not an exec end", () => {
  const out = plain(api.shapeRows([row(1, "user", "see [exec job 7 ended] {}"), row(2, "assistant", '[exec job 7 ended] {"a":1}')]));
  assert.equal(out.length, 2);
  assert.equal(out[0]["muted"], undefined, "mid-text: still the person's bubble");
  assert.deepEqual([out[0]["role"], out[0]["text"]], ["user", "see [exec job 7 ended] {}"]);
  assert.equal(out[1]["muted"], undefined, "an assistant row is never muted");
  assert.equal(out[1]["role"], "assistant");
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
  const page = (to) => Array.from({ length: 200 }, (_, i) => ({ id: to - 199 + i, role: "user", head: "m", bytes: 2 }));
  const asked = [];
  const call = async (args) => {
    asked.push(args);
    const to = args["before"] === undefined ? 600 : (args["before"]) - 1;
    return { rows: page(to), next: to > 200 ? to - 199 : null, total: 600 };
  };
  const t = plain([await api.historyTail(call, 300)])[0];
  const ids = (t["rows"]).map((r) => r["id"]);
  assert.equal(ids.length, 300);
  assert.equal(ids[0], 301, "the 300 newest of 600");
  assert.equal(ids[299], 600, "oldest first, the newest last");
  assert.equal(t["lastId"], 600);
  assert.equal(t["bytes"], 800, "the bytes of the pages read");
  assert.equal(t["earlier"], 300, "the rows not drawn");
  assert.deepEqual(plain(asked), [{ type: "history", limit: 300 }, { type: "history", before: 401, limit: 100 }], "never the oldest page, never more rows than are drawn (#1327)");
});

test("historyTail stops on a null answer and keeps what it read", async () => {
  let n = 0;
  const call = async () => (n++ === 0 ? { rows: [{ id: 1, head: "a" }, { id: 2, head: "b" }], next: 2 } : null);
  const t = plain([await api.historyTail(call)])[0];
  assert.equal(n, 2, "one page, then the null answer");
  assert.deepEqual((t["rows"]).map((r) => r["id"]), [1, 2]);
  assert.equal(t["earlier"], 0);
});

test("ten identical malformed-call reports draw as ONE report row, x10", () => {
  const rows = Array.from({ length: 10 }, (_, i) => row(i + 1, "user", `${MALFORMED} drop the wrapper`));
  const out = plain(api.shapeRows(rows));
  assert.equal(out.length, 1);
  assert.deepEqual([out[0]["kind"], out[0]["text"]], ["report", `${MALFORMED} drop the wrapper ×10`]);
});

test("a correction's line says how many broken calls it stands for and whether the others ran (#1452)", () => {
  assert.deepEqual(api.reportTitle(`${MALFORMED} line 1`), { n: "1 broken call", verbs: "nothing ran" });
  assert.deepEqual(api.reportTitle(`${MALFORMED} line 1 ×10`), { n: "10 broken calls", verbs: "nothing ran" });
  const ran = "[malformed call — the other calls ran] line 2";
  assert.deepEqual(api.reportTitle(ran), { n: "1 broken call", verbs: "the other calls ran" });
  assert.deepEqual(api.reportTitle(`${ran}\n\n${ran}\n\n${ran}\n\n(4 more malformed calls not shown.)`), { n: "7 broken calls", verbs: "the other calls ran" });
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
  const asked = [];
  const call = async (args) => {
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

test("readHead starts before the smallest id drawn (firstId)", async () => {
  const asked = [];
  const call = async (args) => {
    asked.push(args);
    return { rows: [{ id: 41 }, { id: 42 }], next: null };
  };
  const from = api.firstId([{ kind: "card" }, { id: 41 }, { id: 42 }]);
  assert.equal(from, 40, "the first row WITH an id, less one");
  assert.deepEqual(plain(await api.readHead(call, 200, from)).map((r) => r["id"]), [41, 42]);
  assert.deepEqual(plain(asked), [{ type: "rows", limit: 200, after: 40 }], "never from the head's first row");
  assert.equal(api.firstId([{ id: 45 }, { id: 44 }, { id: 46 }]), 43, "a message that came during a reply is drawn behind it (#1277)");
  assert.equal(api.firstId([]), undefined);
});

test("readHead stops on a null answer and keeps the rows read", async () => {
  let n = 0;
  const call = async () => (n++ === 0 ? { rows: [{ id: 1 }], next: 1 } : null);
  assert.deepEqual(plain(await api.readHead(call)).map((r) => r["id"]), [1]);
  assert.equal(n, 2);
});

test("send now is offered only while a reply is generated, and it sends force", () => {
  for (const ph of ["thinking", "streaming"]) assert.equal(api.sendNowShown(ph), true, ph);
  for (const ph of ["idle", "done", "failed", "paused", ""]) assert.equal(api.sendNowShown(ph), false, ph);
  assert.deepEqual(plain(api.sendArgs("hi", "web_1", true)), { type: "send", text: "hi", client_id: "web_1", force: true });
  assert.deepEqual(plain(api.sendArgs("hi", "web_1", false)), { type: "send", text: "hi", client_id: "web_1" });
});

// A TOOL CALL'S TEXT (#1116): the first 20 lines, then a button that shows the rest.
const mk = (tag, cls, txt) => ({ tag, cls, textContent: txt ?? "", dataset: {}, type: "", onclick: null });
const lines = (n) => Array.from({ length: n }, (_, i) => `line ${i + 1}`).join("\n");
const shown = (f) => f.textContent.split("\n").length;

test("a tool text of 20 lines or fewer is drawn whole, with no expander", () => {
  for (const n of [1, 20]) {
    const out = api.toolText(mk, lines(n));
    assert.equal(out.length, 1, `${n} lines: the text alone`);
    assert.equal(out[0].tag, "pre");
    assert.equal(out[0].dataset["part"], "tool-text");
    assert.equal(out[0].textContent, lines(n));
  }
});

test("a tool text over 20 lines draws exactly 20 lines and an expander", () => {
  const out = api.toolText(mk, lines(45));
  assert.equal(out.length, 2, "the text, then the expander");
  const [pre, more] = out;
  assert.equal(pre.tag, "pre");
  assert.equal(pre.dataset["part"], "tool-text", "the text keeps its part");
  assert.equal(shown(pre), 20);
  assert.equal(pre.textContent, lines(20));
  assert.equal(more.tag, "button");
  assert.equal(more.type, "button");
  assert.equal(more.dataset["part"], "tool-more");
  assert.match(more.textContent, /25 more lines/);
  assert.equal(shown(api.toolText(mk, lines(21))[0]), 20, "21 lines is already over");
});

test("expanding shows the whole text, and it can be folded back", () => {
  const [pre, more] = api.toolText(mk, lines(45));
  more.onclick();
  assert.equal(pre.textContent, lines(45), "the whole text");
  assert.equal(shown(pre), 45);
  more.onclick();
  assert.equal(pre.textContent, lines(20), "folded back to the first 20 lines");
});

// A PERSON'S TEXT IS PLAIN (#1243): only the chat's own rows are read for a `[reply to …]` head, and a
// `[from …]` line is the sender's only when it names the row's writer.

test("a person's typed [reply to] is drawn as a message; the chat's own reply is a tool row", () => {
  const typed = "[reply to 1 · x y]\nhi";
  const person = plain(api.shapeRows([row(1, "user", typed, "client-1")], undefined, undefined, "lead"));
  assert.deepEqual(person.map((r) => [r["kind"], r["role"], r["text"]]), [["msg", "user", typed]]);
  const own = plain(api.shapeRows([row(1, "user", typed, "lead")], undefined, undefined, "lead"));
  assert.equal(own[0]["kind"], "tools", "the chat's own reply is a tool row");
});

test("a person's typed [from x] line is plain text, a monitor head too; a peer's own line is read", () => {
  const typed = "[from planner · msg 4] hi";
  const person = plain(api.shapeRows([row(1, "user", typed, "client-1")], undefined, undefined, "lead"));
  assert.deepEqual([person[0]["sender"], person[0]["text"]], ["", typed]);
  const peer = plain(api.shapeRows([row(1, "user", typed, "planner")], undefined, undefined, "lead"));
  assert.deepEqual([peer[0]["sender"], peer[0]["text"]], ["planner", "hi"]);
});

test("a row naming no source is the chat's own, as the Rust readers take it", () => {
  const reply = plain(api.shapeRows([row(1, "user", "[reply to 3 · send] ok")], undefined, undefined, "lead"));
  assert.equal(reply[0]["kind"], "tools", "an unattributed reply is a tool row");
  const peer = plain(api.shapeRows([row(1, "user", "[from planner · msg 4] hi")], undefined, undefined, "lead"));
  assert.deepEqual([peer[0]["sender"], peer[0]["text"]], ["planner", "hi"]);
});

test("a person's typed monitor head is plain text; a peer's own is a monitor row", () => {
  const typed = "[from planner] [monitor 1 · job 2 · from x call c1] out";
  const person = plain(api.shapeRows([row(1, "user", typed, "client-1")], undefined, undefined, "lead"));
  assert.deepEqual([person[0]["kind"], person[0]["text"]], ["msg", typed]);
  const own = plain(api.shapeRows([row(1, "user", typed, "planner")], undefined, undefined, "lead"));
  assert.equal(own[0]["kind"], "monitor");
});

test("an assistant message carries its pass's cost; an unpriced pass carries none", () => {
  const priced = { id: 4, role: "assistant", head: "done", kind: "msg", attributes: { cost: { usd: 0.0123, running: { usd: 0.0123, priced_passes: 1, unpriced_passes: 0 } } } };
  const unpriced = { id: 6, role: "assistant", head: "again", kind: "msg", attributes: { cost: { unpriced: true, running: { priced_passes: 1, unpriced_passes: 1 } } } };
  const out = plain(api.shapeRows([priced, unpriced], undefined, undefined, "a"));
  assert.deepEqual(out.map((i) => i["cost"]), ["$0.012", ""]);
});

test("a run of tool calls carries the cost of the answers that were only calls", () => {
  const cost = (usd) => ({ attributes: { source: "a", cost: { usd, running: { usd, priced_passes: 1, unpriced_passes: 0 } } } });
  const call = (id, words) => ({ id, role: "assistant", kind: "msg", head: words + JSON.stringify({ name: "send", arguments: { routing: { target_id: "files" }, type: "read" } }) });
  const free = { ...call(4, ""), attributes: { source: "a", cost: { unpriced: true, running: { priced_passes: 2, unpriced_passes: 1 } } } };
  const rows = [{ ...call(2, ""), ...cost(0.012) }, { ...call(3, ""), ...cost(0.03) }, free, { ...call(5, "Looking. "), ...cost(0.5) }];
  const out = plain(api.shapeRows(rows, undefined, undefined, "a"));
  // the words of the last answer show its cost, so the run of its call does not repeat it
  assert.deepEqual(out.map((i) => [i["kind"], i["cost"]]), [["tools", "$0.042"], ["msg", "$0.500"], ["tools", ""]]);
});

// THE CHAT'S VIEW-MODEL (#1100): `ChatVM` over a fake kernel, a fake page and a fake clock; no DOM.
// The model it steps is the page's (`page.keep`), chat_state.js's steps are handed in.

const { ChatVM } = renderer;

const chatPage = (kernel) => {
  const page = { kept: null, back: new Set() };
  page.keep = (make) => (page.kept ??= make());
  page.mount = () => () => {};
  page.onReconnect = (fn) => {
    page.back.add(fn);
    return () => page.back.delete(fn);
  };
  return page;
};
const makeChat = (replies) => {
  const kernel = fakeKernel({ replies: { reflect: { id: "lead", display_name: "Lead", provider_id: "p" }, status: { current: null }, inquiries: { inquiries: [] }, rows: { rows: [], next: null }, ...replies } });
  const page = chatPage(kernel);
  const clock = fakeClock(1_000_000);
  const vm = new ChatVM({ agent: fakeAgent(kernel, "lead"), id: "lead", page, state: chatState, clock });
  return { kernel, page, clock, vm };
};
const shownEntries = (vm) => vm.entries.value.map((e) => [e.kind, e.kind === "msg" ? (e.live ? e.text.value : e.text) : e.kind === "inquiry" ? e.q.text : e.kind === "notice" ? e.text : ""]);

test("the view-model boots: reflect, the history, the agent's state, the questions; the head is idle", async () => {
  const { kernel, vm } = makeChat({ history: { rows: [row(1, "user", "hello"), row(2, "assistant", "hi there")] } });
  await flush();
  assert.deepEqual(kernel.sent("lead").map((p) => p.type), ["reflect", "history", "status", "inquiries"]);
  assert.equal(vm.name.value, "Lead");
  assert.equal(vm.placeholder.value, "Message Lead");
  assert.deepEqual(shownEntries(vm), [["msg", "hello"], ["msg", "hi there"]]);
  assert.deepEqual(vm.head.value, { state: "idle", glyph: "", label: "", phase: "idle", reason: "", about: [], cost: "", status: "", stop: false, sendNow: false, setup: false, down: false });
});

test("a send is queued, settles by its stored row, and the composer empties (#1245)", async () => {
  const stored = [];
  const { kernel, page, vm } = makeChat({ history: () => ({ rows: stored.slice() }), send: { accepted: true, re: 1 } });
  await flush();
  vm.typed("plan it");
  vm.press();
  assert.deepEqual(vm.queue.value.map((q) => q.text), ["plan it"]);
  assert.equal(vm.draft.value, "");
  assert.equal(vm.head.value.stop, true, "a queued send shows Stop");
  assert.deepEqual(kernel.sent("lead", "send"), [{ type: "send", text: "plan it", client_id: page.kept.me }]);
  stored.push(row(1, "user", "plan it"));
  vm.resync();
  await flush();
  await flush();
  assert.deepEqual(vm.queue.value, []);
  assert.deepEqual(shownEntries(vm), [["msg", "plan it"]]);
});

test("the send button stops a running call of this view when the composer is empty", async () => {
  const { kernel, page, vm } = makeChat({ history: { rows: [] }, stop: {} });
  await flush();
  kernel.emit("lead", { type: "status", source: "lead", client_id: page.kept.me, phase: "thinking", detail: { send_id: "a" } });
  assert.deepEqual([vm.head.value.state, vm.head.value.label, vm.head.value.status, vm.head.value.sendNow], ["working", "thinking", "thinking…", true]);
  vm.press();
  assert.deepEqual(kernel.sent("lead", "stop"), [{ type: "stop" }]);
  assert.equal(vm.escape(), true, "Escape stops it too");
});

test("a live thought streams into its entry and is summed up with its time at its end", async () => {
  const { kernel, page, clock, vm } = makeChat({ history: { rows: [] } });
  await flush();
  const ev = (p) => kernel.emit("lead", { source: "lead", client_id: page.kept.me, ...p });
  ev({ type: "part_start", kind: "thinking", stream_id: "t" });
  ev({ type: "part_delta", stream_id: "t", text: "who " });
  ev({ type: "part_delta", stream_id: "t", text: "first" });
  const [e] = vm.entries.value;
  assert.deepEqual([e.kind, e.text.value, e.busy.value, e.summary.value], ["think", "who first", true, "thinking"]);
  clock.tick(2500);
  ev({ type: "part_end", stream_id: "t" });
  assert.deepEqual([e.busy.value, e.summary.value], [false, "thought for 2.5s"]);
  ev({ type: "part_start", kind: "thinking", stream_id: "u" });
  ev({ type: "part_end", stream_id: "u" });
  assert.equal(vm.entries.value.length, 1, "an empty thought leaves no entry");
  ev({ type: "part_start", kind: "text", stream_id: "x" });
  ev({ type: "part_delta", stream_id: "x", text: "half" });
  ev({ type: "part_abort", stream_id: "x", reason: "stopped" });
  assert.equal(vm.entries.value[1].notSent.value, "stopped", "an aborted text is marked not sent");
});

// a call the model writes in its own form is text to the live stream; the stored row holds it in ours
test("the raw text of a call in the model's own form goes once its answer is stored: the words and a tool row stand, with no reload (#951)", async () => {
  const stored = [row(1, "user", "read the notes")];
  const { kernel, page, clock, vm } = makeChat({ history: (_, p) => ({ rows: stored.filter((r) => p.after === undefined || r.id > p.after) }) });
  await flush();
  const ev = (p) => kernel.emit("lead", { source: "lead", client_id: page.kept.me, ...p });
  const settle = async () => {
    clock.tick(300);
    await flush();
  };
  // one answer: it streams `words` and the raw call, ends, and is stored with the call in our form
  const answer = async (id, words, raw) => {
    ev({ type: "status", phase: "thinking", detail: { send_id: `s${id}` } });
    await settle();
    ev({ type: "part_start", kind: "text", stream_id: `p${id}` });
    ev({ type: "part_delta", stream_id: `p${id}`, text: `${words}\n` });
    ev({ type: "part_delta", stream_id: `p${id}`, text: raw });
    assert.deepEqual(shownEntries(vm).at(-1), ["msg", `${words}\n${raw}`], "the stream shows what the model writes");
    ev({ type: "part_end", stream_id: `p${id}` });
    ev({ type: "status", phase: "done", detail: { send_id: `s${id}`, reason: "ok" } });
    stored.push(row(id, "assistant", `${words}\n${JSON.stringify({ name: "send", arguments: { routing: { target_id: "files" }, type: "read" } })}`, "lead"));
    await settle();
  };
  const calls = () => vm.entries.value.filter((e) => e.kind === "tools").map((e) => e.calls.map((c) => `${c.target} ${c.verb}`));
  await answer(2, "Reading them.", '<invoke name="send">\n<parameter name="type">read</parameter>\n</invoke>');
  assert.deepEqual(shownEntries(vm), [["msg", "read the notes"], ["msg", "Reading them."], ["tools", ""]]);
  assert.deepEqual(calls(), [["files read"]]);
  // the next answer of the same view too: the first one's drawing is not what a fresh view owes itself
  stored.push(row(3, "user", "[reply to 7 · files read · ↑2 · 1 of 1 in batch 2]\nok", "lead"));
  await answer(4, "Once more.", "<tool_call>\n<function=send>\n<parameter=type>read</parameter>\n</function>\n</tool_call>");
  assert.deepEqual(shownEntries(vm), [["msg", "read the notes"], ["msg", "Reading them."], ["tools", ""], ["msg", "Once more."], ["tools", ""]]);
  assert.deepEqual(calls(), [["files read"], ["files read"]]);
  assert.equal(kernel.sent("lead", "reflect").length, 1, "the view never started again");
  vm.dispose();
});

test("a question opens a card; the answer is a message in the chat with the question's re (#1260)", async () => {
  let open = [{ re: 4, text: "which one?", kind: "single", options: ["a", { value: "b", label: "Bee" }], ts: 280 }];
  const { kernel, page, vm } = makeChat({ history: { rows: [] }, inquiries: () => ({ inquiries: open }), send: { accepted: true, re: 9 } });
  await flush();
  const [card] = vm.entries.value;
  assert.deepEqual(card.q, { re: 4, kind: "single", text: "which one?", options: [{ value: "a", label: "a" }, { value: "b", label: "Bee" }], ts: 280 });
  assert.equal(vm.head.value.label, "asks you · 12 min");
  assert.equal(vm.head.value.status, "", "the line over the composer counts them");
  open = [];
  vm.answer(card, "b", "Bee");
  assert.equal(card.state.value, "sending");
  vm.answer(card, "a", "a");
  await flush();
  await flush();
  assert.deepEqual(kernel.sent("lead", "send"), [{ type: "send", text: "b", client_id: page.kept.me, re: 4 }], "one answer, in the chat");
  assert.deepEqual([card.state.value, card.status.value], ["answered", "✓ you answered: Bee"]);
  assert.deepEqual(vm.entries.value, [card], "the answered card stays");
  assert.equal(vm.head.value.state, "idle");
});

test("a refused answer opens the card again with the reason", async () => {
  const { vm } = makeChat({ history: { rows: [] }, inquiries: { inquiries: [{ re: 2, text: "ok?", kind: "confirm" }] }, send: { error: "closed" } });
  await flush();
  const [card] = vm.entries.value;
  vm.answerTyped(card, "   ");
  assert.equal(card.state.value, "open", "an empty typed answer sends nothing");
  vm.answer(card, "yes");
  await flush();
  assert.deepEqual([card.state.value, card.status.value], ["open", "✕ closed"]);
});

test("a status read before a call ended and answered after it leaves no Stop behind", async () => {
  const { kernel, page, clock, vm } = makeChat({ history: { rows: [] }, status: undefined });
  const me = page.kept.me, running = { current: { is_mine: true, send_id: "s2", phase: "thinking", started_at: 280 } };
  await flush();
  kernel.resolve("status", { current: null });
  await flush();
  const say = (phase, sid, more = {}) => kernel.emit("lead", { type: "status", phase, source: "lead", client_id: me, detail: { send_id: sid, ...more } });
  say("thinking", "s1");
  say("done", "s1", { reason: "ok" });
  clock.tick(300);
  // the read asked at the first call's end is answered while the second runs, and lands after its end
  say("thinking", "s2");
  assert.equal(vm.head.value.stop, true);
  say("done", "s2", { reason: "ok" });
  kernel.resolve("status", running);
  await flush();
  clock.tick(300);
  await flush();
  while (kernel.held.some((h) => h.payload.type === "status")) kernel.resolve("status", { current: null });
  await flush();
  assert.deepEqual([page.kept.inflight, vm.head.value.stop], [null, false]);
});

test("an answer after another screen's: the card goes and a line says it was not taken", async () => {
  let open = [{ re: 2, text: "ok?", kind: "confirm" }];
  const { vm } = makeChat({ history: { rows: [] }, inquiries: () => ({ inquiries: open }), send: { error: "question 2 is already answered", reason: "not_found", arg: "re" } });
  await flush();
  const [card] = vm.entries.value;
  open = [];
  vm.answer(card, "yes");
  await flush();
  await flush();
  assert.deepEqual(vm.entries.value.map((e) => [e.kind, e.text]), [["notice", "✕ already answered elsewhere: your answer “yes” was not taken"]]);
  assert.equal(vm.head.value.state, "idle");
});

test("dispose ends the watch, the reconnect hook and the clock; a reply after it changes nothing", async () => {
  const kernel = fakeKernel();
  const page = chatPage(kernel);
  const clock = fakeClock(0);
  const vm = new ChatVM({ agent: fakeAgent(kernel, "lead"), id: "lead", page, state: chatState, clock });
  assert.deepEqual([kernel.watching("lead"), page.back.size, clock.pending()], [1, 1, 1]);
  vm.dispose();
  assert.deepEqual([kernel.watching("lead"), page.back.size, clock.pending()], [0, 0, 0]);
  kernel.resolve("reflect", { id: "lead", display_name: "Late" });
  await flush();
  assert.equal(vm.name.value, "");
  assert.deepEqual(kernel.sent("lead").map((p) => p.type), ["reflect", "history"]);
});

// #1290: what the chat's own calls run, as its rows say it, in order: the replies to its own calls
// (each with the agent the call went to), its jobs' end messages; a person's typed one is plain text.
test("the chat's own calls in its rows: each reply with the agent and verb, a job's end; a person's typed reply is none", () => {
  const start = '[reply to 5 · shell start]\n{"job_id":7,"status":"running","pty":false}';
  const batch = '[reply to 6 · shell monitor · 1 of 2 in batch ab]\n{"monitor_id":9,"job_id":7}\n\n[reply to 7 · notes read · "t" · 2 of 2 in batch ab]\nhello';
  const rows = [
    row(1, "user", start),
    row(2, "user", batch.replace(/\n/g, " ").slice(0, 60), "lead"),
    row(3, "user", '[reply to 1 · shell start]\n{"job_id":8,"status":"running"}', "web_x"),
    row(4, "assistant", '{"name":"send","arguments":{"routing":{"target_id":"shell"},"type":"start"}}'),
    row(5, "user", '[exec job 7 ended] {"job_id":7,"status":"done","exit_code":0}'),
    { ...row(6, "user", "[reply to 8 · shell start] {}"), kind: "notice" },
  ];
  rows[1].bytes = batch.length;
  const facts = renderer.runsOf(rows, new Map([[2, batch]]), "lead");
  assert.deepEqual(facts, [
    { reply: { target: "shell", verb: "start", text: '{"job_id":7,"status":"running","pty":false}' } },
    { reply: { target: "shell", verb: "monitor", text: '{"monitor_id":9,"job_id":7}' } },
    { reply: { target: "notes", verb: "read", text: "hello" } },
    { ended: 7 },
  ]);
  // only the head read (no whole text): a head cut short is no JSON, so the step takes nothing from it
  const cut = renderer.runsOf([rows[1]], undefined, "lead");
  const m = chatState.cmNew("web_a");
  assert.equal(chatState.cmRan(m, cut), false);
  assert.equal(chatState.cmRan(m, facts), true);
  assert.deepEqual([{ ...m.jobs }, { ...m.monitors }, chatState.runsText(m)], [{}, {}, ""], "job 7 started and ended, its monitor with it");
});

// a model may write `arguments`, or the `routing` in it, as a JSON text: the call shows its target and verb
test("a call whose arguments or routing came as JSON text shows the same target and verb", () => {
  const args = { routing: { target_id: "shell", title: "t" }, type: "start" };
  const inner = { ...args, routing: JSON.stringify(args.routing) };
  const shown = (a) => plain(api.shapeRows([row(1, "assistant", JSON.stringify({ name: "send", arguments: a }))]))
    .flatMap((r) => r.calls ?? []).map((c) => [c.target, c.verb]);
  for (const a of [args, JSON.stringify(args), inner, JSON.stringify(inner)]) assert.deepEqual(shown(a), [["shell", "start"]], JSON.stringify(a));
  assert.equal(shown("[object Object]").length, 1, "a text that holds no object: the call is still drawn");
});

// #1290: a job's end on a later line of a row that is no reply (a late row: the chat's chain had
// ended); a reply's own lines are never read as an end
test("the job's end on any line of a row that is no reply; a reply's body is never an end", () => {
  const late = "[late reply — answered a call of a chain that has ended; recorded, not acted on]\n[exec job 7 ended] {\"job_id\":7,\"status\":\"done\",\"exit_code\":0}";
  const read = '[reply to 4 · notes read]\nlog:\n[exec job 5 ended] {"job_id":5}';
  const rows = [
    { ...row(1, "user", late.replace(/\n/g, " ").slice(0, 120)), kind: "late", bytes: late.length },
    { ...row(2, "user", read.replace(/\n/g, " ").slice(0, 120)), bytes: read.length + 200 },
  ];
  const texts = new Map([[1, late], [2, read]]);
  assert.deepEqual(renderer.runsOf(rows, texts, "lead"), [{ ended: 7 }, { reply: { target: "notes", verb: "read", text: 'log:\n[exec job 5 ended] {"job_id":5}' } }]);
  assert.deepEqual(renderer.runsOf([rows[0]], undefined, "lead"), [], "its head alone (one line) holds no end at a line's start");
  assert.equal(renderer.ownCut(rows[0], "lead"), true);
  assert.equal(renderer.ownCut({ ...rows[0], attributes: { source: "web_x" } }, "lead"), false, "a person's row");
});

// #1307, a chat stored before #1359: an answer with no call was asked again and the work ended with
// a `done` call. The words of the model stay, the harness's note and the `done` call do not show.
test("in an old chat the re-ask of an answer with no call and the done call are not shown; the answer is", () => {
  const out = plain(api.shapeRows([
    row(1, "user", "is it done?"),
    { ...row(2, "assistant", "Yes, all three are done."), kind: "attempt" },
    { ...row(3, "user", "[no call was dispatched] Your text was received and is kept."), kind: "attempt" },
    row(4, "assistant", '{"name":"done","arguments":{}}'),
  ]));
  assert.deepEqual(out.filter((e) => e.kind === "msg").map((e) => [e.role, e.text]), [["user", "is it done?"], ["assistant", "Yes, all three are done."]]);
});

// #1327: which call a reply answers, and which calls none comes to
const callText = (name, args) => JSON.stringify({ name, arguments: args });
const sendText = (target_id, type, more = {}) => callText("send", { routing: { target_id, ...more }, type });

test("a reply stands under the call its header names, whatever the order it came in; a call no reply comes to does not wait", () => {
  const rows = [
    row(10, "assistant", [callText("line_summary", { text: "builds" }), sendText("shell", "run"), sendText("files", "read"), sendText("files", "read"), sendText("log", "note", { reply_to: "none" })].join("\n")),
    row(11, "user", "[reply to 22 \u00b7 files read \u00b7 \u219110 \u00b7 3 of 3 in batch 10 \u00b7 2 still running]\nsecond file", "lead"),
    row(12, "user", "hello", "user"),
    row(13, "user", "[reply to 21 \u00b7 files read \u00b7 \u219110 \u00b7 2 of 3 in batch 10 \u00b7 1 still running]\nfirst file", "lead"),
    row(14, "assistant", callText("done", {})),
  ];
  const out = plain(api.shapeRows(rows, undefined, undefined, "lead"));
  assert.deepEqual(out.map((e) => e.kind), ["tools", "msg", "tools"]);
  assert.deepEqual(
    out[0].calls.map((c) => [c.target, c.verb, c.waits, c.reply === null ? null : c.reply.split("\n")[1]]),
    [
      ["line_summary", "", false, null],
      ["shell", "run", true, null],
      ["files", "read", true, "first file"],
      ["files", "read", true, "second file"],
      ["log", "note", false, null],
    ],
  );
  assert.deepEqual(out[2].calls.map((c) => [c.target, c.waits]), [["done", false]], "a finished run waits for nothing");
  // a `send` to a list is one call per recipient, as the kernel sends it: `to` goes over `target_id`
  const listed = plain(api.shapeRows([
    row(20, "assistant", [sendText("w9", "send", { to: ["w1", " w2 "] }), sendText(undefined, "send", { to: "w3" }), sendText("files", "read", { to: [] })].join("\n")),
    row(21, "user", "[reply to 31 \u00b7 w2 send \u00b7 \u219120 \u00b7 2 of 4 in batch 20 \u00b7 3 still running]\nack 2", "lead"),
    row(22, "user", "[reply to 30 \u00b7 w1 send \u00b7 \u219120 \u00b7 1 of 4 in batch 20 \u00b7 2 still running]\nack 1", "lead"),
    row(23, "user", "[reply to 33 \u00b7 files read \u00b7 \u219120 \u00b7 4 of 4 in batch 20 \u00b7 1 still running]\na file", "lead"),
  ], undefined, undefined, "lead"));
  assert.deepEqual(
    listed.flatMap((e) => e.calls.map((c) => [c.target, c.verb, c.reply === null ? null : c.reply.split("\n")[1]])),
    [["w1", "send", "ack 1"], ["w2", "send", "ack 2"], ["w3", "send", null], ["files", "read", "a file"]],
  );
  assert.deepEqual(plain(api.callsOut(listed)), [{ target: "w3", verb: "send" }]);
});

test("the report of a malformed call beside calls that ran is a report, not a call's reply or the person's bubble", () => {
  const report = "[malformed call — the other calls ran] line 2, col 1:\n  {";
  const out = plain(api.shapeRows([
    row(1, "assistant", sendText("files", "read")),
    row(2, "user", `[reply to - · - -]\n${report}`, "lead"),
    row(3, "user", "[reply to 9 · files read · ↑1 · 1 of 1 in batch 1]\n[malformed call — the other calls ran] in a file", "lead"),
  ], undefined, undefined, "lead"));
  assert.deepEqual(out.map((e) => [e.kind, e.text]), [["tools", undefined], ["report", report]]);
  assert.match(out[0].calls[0].reply, /in a file$/, "a reply that quotes one is the call's reply");
});

// #1358: a call refused with its answer has no reply; the header of a reply says how many still run
test("no call of an answer is waited for once a reply or the report says that none of them runs", () => {
  const answer = (...calls) => row(1, "assistant", calls.join("\n"));
  const run = sendText("shell", "run"), read = sendText("files", "read");
  const report = (id, left) => ({ ...row(id, "user", `[reply to - · - - · ↑1${left}]\n[malformed call — the other calls ran] line 2`, "lead"), kind: "notice" });
  const reply = (id, left) => row(id, "user", `[reply to 7 · files read · ↑1${left}]\na file`, "lead");
  const waiting = (...rows) => api.callsOut(api.shapeRows(rows, undefined, undefined, "lead")).map((c) => `${c.target} ${c.verb}`);
  assert.deepEqual(waiting(answer(run, run)), ["shell run", "shell run"], "stored, no word of them yet");
  assert.deepEqual(waiting(answer(run, callText("done", {}), run), report(2, "")), [], "the harness ran the other call, refused these two");
  const still = [answer(run, read, run), report(2, " · 1 still running")];
  assert.deepEqual(waiting(...still), ["shell run", "files read", "shell run"], "one runs, and which is not told");
  assert.deepEqual(waiting(...still, reply(3, "")), [], "the last reply is in");
  // another answer's calls go on
  const other = row(4, "assistant", run);
  assert.deepEqual(waiting(...still, other, reply(5, "")), ["shell run"]);
  // a report in the same row as a reply, the way both come in one message
  assert.deepEqual(waiting(answer(run, read), row(2, "user", "[reply to - · - - · ↑1]\n[malformed call — the other calls ran] x\n\n[reply to 7 · files read · ↑1]\na file", "lead")), []);
});

// #1327: a call and its reply are JSON on one line: what counts is the rows they take on the screen
test("one-line JSON is laid out and a long line counts as the rows it wraps to, so both are cut", () => {
  const files = Array.from({ length: 40 }, (_, i) => `f${i}`);
  const [pre, more] = api.toolText(mk, `[reply to 8 · files list]\n${JSON.stringify({ files })}`);
  assert.deepEqual(pre.textContent.split("\n").slice(0, 4), ["[reply to 8 · files list]", "{", '  "files": [', '    "f0",']);
  assert.equal(shown(pre), 20);
  assert.match(more.textContent, /^show 25 more lines$/);
  const content = "0123456789".repeat(1000);
  const call = JSON.stringify({ name: "send", arguments: { type: "write", content } });
  const [args, rest] = api.toolText(mk, call);
  assert.ok(args.textContent.length < 2000, `cut: ${args.textContent.length}`);
  assert.match(rest.textContent, /^show \d+ more lines$/);
  rest.onclick();
  assert.equal(args.textContent, JSON.stringify(JSON.parse(call), null, 2), "a press shows it whole");
});

test("a late row is muted, not the person's bubble, and the job's end or the reply it holds is laid out", () => {
  const head = "[late reply — answered a call of a chain that has ended; recorded, not acted on]";
  const late = (id, text) => ({ ...row(id, "user", `${head}\n${text}`, "lead"), kind: "late" });
  const out = plain(api.shapeRows([late(1, '[exec job 7 ended] {"job_id":7}'), late(2, '[reply to 8 · files read]\n{"eof":true}'), late(3, "[reply to 9 · files read] gone")], undefined, undefined, "lead"));
  assert.deepEqual(out.map((e) => [e.muted, e.text]), [
    [true, `${head}\n[exec job 7 ended]\n{\n  "job_id": 7\n}`],
    [true, `${head}\n[reply to 8 · files read]\n{\n  "eof": true\n}`],
    [true, `${head}\n[reply to 9 · files read] gone`],
  ]);
});

// the page hands the view-model chat_state's steps by name: one it calls and is not handed breaks every chat on the
// page, and no unit that hands in the whole module sees it
test("every step of chat_state the renderer calls is handed in on the page", async () => {
  const { readFile } = await import("node:fs/promises");
  const src = await readFile(new URL("../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js", import.meta.url), "utf8");
  const handed = /state: \{ ([^}]+) \}/.exec(src)[1].split(", ");
  const called = Object.keys(chatState).filter((name) => new RegExp(`\\b(st|state|this\\.st|this\\.state|this\\.s)\\.${name}\\b`).test(src));
  assert.ok(called.length > 20, `${called.length} steps called`);
  assert.deepEqual(called.filter((name) => !handed.includes(name)), []);
});
