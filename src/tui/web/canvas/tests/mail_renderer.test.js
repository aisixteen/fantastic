import { test } from "node:test";
import assert from "node:assert/strict";
import { MailVM, badgeOf, mount, rereadOf } from "../../../../lib/rust/crates/bundles/fantastic-mail/src/mail_renderer.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE MAIL VIEW-MODEL (#1100): the account's plain reflect, each mailbox's unseen count by its own
// `list`, the waiting sends by `inquiries`, and a re-read of only what a published event names.
// No DOM for the view-model.

const REFLECT = {
  account: "me@example.org",
  login: "password",
  mailboxes: ["INBOX", "Archive"],
  recent_sends: [
    { subject: "first", ts: 1, to: ["a@example.org"], approved_by: "person" },
    { subject: "", ts: "x", to: [] },
  ],
};

const make = (over = {}) => {
  const state = { reflect: REFLECT, unseen: { INBOX: 3, Archive: 0 }, inquiries: [] };
  Object.assign(state, over);
  const kernel = fakeKernel({
    replies: {
      reflect: () => state.reflect,
      list: (_t, p) => ({ messages: new Array(state.unseen[p.mailbox]).fill({}) }),
      inquiries: () => ({ inquiries: state.inquiries }),
    },
  });
  const vm = new MailVM({ agent: fakeAgent(kernel, "mail"), id: "mail" });
  return { kernel, vm, state };
};

test("the account, its mailboxes with their unseen counts, the sends (newest first)", async () => {
  const { kernel, vm } = make();
  await flush();
  const s = vm.shown.value;
  assert.equal(s.name, "me@example.org");
  assert.equal(s.login, "sign-in: password");
  assert.deepEqual(s.boxes, [
    { name: "INBOX", text: "3 unseen", cls: "badge new" },
    { name: "Archive", text: "0 unseen", cls: "badge" },
  ]);
  assert.deepEqual(s.sends.map((x) => x.subject), ["(no subject)", "first"]);
  assert.equal(s.sends[1].to, "to a@example.org · approved by person");
  assert.equal(s.sends[0].when, "");
  assert.deepEqual(s.pending, []);
  assert.deepEqual(kernel.sent("mail", "list"), [
    { type: "list", mailbox: "INBOX", unseen: true, limit: 100 },
    { type: "list", mailbox: "Archive", unseen: true, limit: 100 },
  ]);
  assert.deepEqual(kernel.sent("mail", "reflect"), [{ type: "reflect" }]);
});

test("the badge: a hundred is '100+', an unreadable box is unavailable", () => {
  assert.deepEqual(badgeOf(undefined), { text: "…", cls: "badge" });
  assert.deepEqual(badgeOf(100), { text: "100+ unseen", cls: "badge new" });
  assert.deepEqual(badgeOf(null), { text: "unavailable", cls: "badge err" });
  assert.deepEqual(badgeOf("down"), { text: "unavailable", cls: "badge" });
});

test("an event names what is read again: sent, marked, inquiry of this agent; nothing else", () => {
  assert.equal(rereadOf({ type: "sent", message_id: "m" }, "mail"), "sends");
  assert.equal(rereadOf({ type: "sent" }, "mail"), "");
  assert.equal(rereadOf({ type: "marked", mailbox: "INBOX" }, "mail"), "box");
  assert.equal(rereadOf({ type: "inquiry_opened", holder: "mail" }, "mail"), "pending");
  assert.equal(rereadOf({ type: "inquiry_closed", holder: "other" }, "mail"), "");
  assert.equal(rereadOf({ type: "sent", message_id: "m", error: "x" }, "mail"), "");
  assert.equal(rereadOf(null, "mail"), "");
});

test("a marked message reads that box's count only; a send reads the reflect only; an inquiry reads inquiries only", async () => {
  const { kernel, vm, state } = make();
  await flush();
  const mark = kernel.calls.length;
  state.unseen.INBOX = 1;
  kernel.emit("mail", { type: "marked", mailbox: "INBOX" });
  await flush();
  assert.deepEqual(kernel.calls.slice(mark).map((c) => c.payload.type), ["list"]);
  assert.equal(vm.shown.value.boxes[0].text, "1 unseen");
  kernel.emit("mail", { type: "marked", mailbox: "Elsewhere" });
  await flush();
  assert.equal(kernel.calls.length, mark + 1, "a box the view does not list is not counted");

  state.reflect = { ...REFLECT, recent_sends: [{ subject: "second", ts: 2, to: ["b"], approved_by: "p" }] };
  kernel.emit("mail", { type: "sent", message_id: "m2" });
  await flush();
  assert.deepEqual(vm.shown.value.sends.map((x) => x.subject), ["second"]);
  assert.equal(vm.shown.value.boxes[0].text, "1 unseen", "the counts stay");

  state.inquiries = [{ re: "r1", text: "send it?" }];
  const before = kernel.calls.length;
  kernel.emit("mail", { type: "inquiry_opened", holder: "mail" });
  await flush();
  assert.deepEqual(kernel.calls.slice(before).map((c) => c.payload.type), ["inquiries"]);
  assert.deepEqual(vm.shown.value.pending, [{ re: "re r1", text: "send it?" }]);
});

test("a failed reflect shows the agent's id only; a late reply after dispose changes nothing", async () => {
  const kernel = fakeKernel({ replies: { reflect: () => Promise.reject(new Error("x")) } });
  const vm = new MailVM({ agent: fakeAgent(kernel, "mail"), id: "mail" });
  await flush();
  assert.deepEqual(vm.shown.value, { failed: true, name: "mail" });
  const k2 = fakeKernel();
  const v2 = new MailVM({ agent: fakeAgent(k2, "mail"), id: "mail" });
  v2.dispose();
  assert.equal(k2.watching("mail"), 0);
  k2.resolve("reflect", REFLECT);
  await flush();
  assert.equal(v2.shown.value, null);
});

class El {
  children = [];
  className = "";
  textContent = "";
  id = "";
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  append(...cs) {
    this.children.push(...cs);
  }
  replaceChildren() {
    this.children = [];
  }
  remove() {}
}
const ids = (el, out = {}) => {
  if (typeof el === "string") return out;
  if (el.id) out[el.id] = el;
  for (const c of el.children) ids(c, out);
  return out;
};

test("mount draws the parts by their ids and unmounting ends the watch", async () => {
  const k = fakeKernel({ replies: { reflect: REFLECT, list: { messages: [{}] }, inquiries: { inquiries: [] } } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, id: "mail", agent: fakeAgent(k, "mail") });
    await flush();
    const parts = ids(body);
    assert.equal(parts.name.children[0], "me@example.org");
    assert.equal(parts.boxes.children.length, 2);
    assert.equal(parts.sends.children.length, 2);
    unmount();
    assert.equal(k.watching("mail"), 0);
  } finally {
    delete globalThis.document;
  }
});

test("the page's socket came back: the account and its counts are read again", async () => {
  const kernel = fakeKernel({ replies: { reflect: REFLECT, list: { messages: [] }, inquiries: { inquiries: [] } } });
  const page = fakePage();
  const vm = new MailVM({ agent: fakeAgent(kernel, "mail"), id: "mail", page });
  await flush();
  page.reconnect();
  await flush();
  assert.deepEqual([kernel.sent("mail", "reflect").length, kernel.sent("mail", "list").length], [2, 4]);
  vm.dispose();
  assert.equal(page.listening(), 0);
});

// A WAITING SEND IS ANSWERED ON THE PAGE (#697): the yes and the no each go to the agent's own
// `answer_inquiry` with the raw `re`, once; what refused it is shown and the send stays answerable.

const WAITING = [{ re: 7, text: "to: a@example.org" }, { re: 9, text: "to: b@example.org" }];

test("an answer names its send by the raw re, goes once while it is on its way, then reads the waiting sends again", async () => {
  const { kernel, vm, state } = make({ inquiries: WAITING });
  await flush();
  void vm.answer(9, true);
  void vm.answer(9, false);
  assert.deepEqual(kernel.sent("mail", "answer_inquiry"), [{ type: "answer_inquiry", re: 9, answer: true }]);
  assert.deepEqual(vm.answering.value, [9]);
  const before = kernel.sent("mail", "inquiries").length;
  state.inquiries = [WAITING[0]];
  kernel.resolve("answer_inquiry", { sent: true, answered: 9, asker: "ai" });
  await flush();
  assert.deepEqual(vm.answering.value, []);
  assert.equal(vm.refused.value, "");
  assert.equal(kernel.sent("mail", "inquiries").length, before + 1);
  assert.deepEqual(vm.shown.value.pending.map((i) => i.re), ["re 7"]);
});

test("a refused answer is shown, the send stays answerable, and the next answer clears it", async () => {
  const { kernel, vm } = make({ inquiries: WAITING });
  await flush();
  void vm.answer(7, true);
  kernel.resolve("answer_inquiry", { error: "only a person answers", reason: "not_allowed" });
  await flush();
  assert.equal(vm.refused.value, "re 7: only a person answers");
  assert.deepEqual(vm.answering.value, []);
  void vm.answer(7, false);
  assert.equal(vm.refused.value, "");
  assert.deepEqual(kernel.sent("mail", "answer_inquiry").map((p) => p.answer), [true, false]);
});

test("each waiting send draws its own Send and Do not send; a press answers that send and disables its two", async () => {
  const k = fakeKernel({ replies: { reflect: REFLECT, list: { messages: [] }, inquiries: { inquiries: WAITING } } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, id: "mail", agent: fakeAgent(k, "mail") });
    await flush();
    const buttons = () => ids(body).pending.children.map((c) => c.children[2].children);
    assert.deepEqual(buttons().map((two) => two.map((b) => b.textContent)), [["Send", "Do not send"], ["Send", "Do not send"]]);
    buttons()[1][0].onclick();
    buttons()[0][1].onclick();
    assert.deepEqual(k.sent("mail", "answer_inquiry"), [
      { type: "answer_inquiry", re: 9, answer: true },
      { type: "answer_inquiry", re: 7, answer: false },
    ]);
    await flush();
    assert.deepEqual(buttons().map((two) => two.map((b) => b.disabled)), [[true, true], [true, true]]);
    k.resolve("answer_inquiry", { error: "the server refused the mail", reason: "failed" });
    await flush();
    assert.deepEqual(ids(body).refused.children, ["re 9: the server refused the mail"]);
    assert.deepEqual(buttons().map((two) => two[0].disabled), [true, false]);
    unmount();
  } finally {
    delete globalThis.document;
  }
});
