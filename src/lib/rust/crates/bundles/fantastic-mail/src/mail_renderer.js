// mail's renderer (`export function mount(ctx)`): the account, its mailboxes with
// their unseen counts, the sends waiting for the person, and the recent sends. It
// reads its plain `reflect` (`agent.reflect`) and its own verbs
// `list` and `inquiries`, and reads again on what the agent publishes.
// MVVM (#1100): `MailVM` holds the account, the unseen counts, the waiting sends and the
// recent ones; `render` draws them as TEXT; an event the agent publishes reads again only
// what it names.
// A WAITING SEND IS ANSWERED HERE: "Send" and "Do not send" on its card. The kernel takes the
// answer only from the page opened on this agent; a refusal, or a mail that could not go after
// the yes, is shown above the cards.
import { ViewModel, batch, computed, signal, view } from "@fantastic/client/vm.js";

const CSS = `
.view{padding:20px max(24px, calc((100% - 780px) / 2));color:var(--fc-color-text-primary);font:14px/1.5 var(--fc-font-family-sans);box-sizing:border-box;height:100%;overflow:auto}
.view *{box-sizing:border-box}
h1{font-size:18px;margin:0}
/* a host with a head of its own over the view names the agent there */
:host([data-host-head]) h1{display:none}
:host([data-host-head]) .view{padding-top:6px}
h2{font-size:12px;font-weight:600;letter-spacing:.04em;text-transform:uppercase;color:var(--fc-color-text-subtle);margin:22px 0 8px}
.sub{color:var(--fc-color-text-muted)}
.card{background:var(--fc-color-surface-raised);border:1px solid var(--fc-color-line-faint);border-radius:var(--fc-radius-card);padding:10px 12px;margin:0 0 8px}
.row{display:flex;justify-content:space-between;gap:12px;align-items:baseline}
.badge{font-size:12px;border-radius:var(--fc-radius-pill);padding:1px 9px;background:var(--fc-color-surface-well);color:var(--fc-color-text-muted)}
.badge.new{background:var(--fc-color-accent-base);color:var(--fc-color-accent-on)}
.warn{border-color:var(--fc-color-status-warn-line);background:var(--fc-color-status-warn-surface)}
.err{color:var(--fc-color-status-error)}
.mono{font-family:var(--fc-font-family-mono);font-size:12px;color:var(--fc-color-text-code)}
pre{white-space:pre-wrap;margin:6px 0 0;font:inherit}
.acts{display:flex;gap:8px;margin-top:10px}
button{background:transparent;border:1px solid color-mix(in srgb, var(--fc-color-accent-base) 40%, transparent);color:var(--fc-color-accent-base);border-radius:var(--fc-radius-control);font:inherit;cursor:pointer;padding:2px 12px}
button:disabled{opacity:.5;cursor:default}
`;

/** What an unseen count shows: its text and its badge's class. */
export function badgeOf(count) {
  if (count === undefined) return { text: "…", cls: "badge" };
  if (count === "down") return { text: "unavailable", cls: "badge" };
  if (count === null) return { text: "unavailable", cls: "badge err" };
  return { text: count === 100 ? "100+ unseen" : count + " unseen", cls: count > 0 ? "badge new" : "badge" };
}

/** What an event the agent published asks the view to read again: a closed list. "sends" (a mail
 *  was sent), "box" (a message was marked: that box's count), "pending" (a send's question to the
 *  person opened or closed), or "". */
export function rereadOf(ev, id) {
  if (!ev || typeof ev !== "object" || typeof ev.error === "string") return "";
  if (ev.type === "sent" && typeof ev.message_id === "string") return "sends";
  if (ev.type === "marked" && typeof ev.mailbox === "string") return "box";
  if ((ev.type === "inquiry_opened" || ev.type === "inquiry_closed") && ev.holder === id) return "pending";
  return "";
}

const when = (ts) => (typeof ts === "number" ? new Date(ts * 1000).toLocaleString() : "");

//   inputs     account (the last reflect, or {}), counts (mailbox -> unseen), sends (the reflect's
//              recent sends), pending (the `inquiries` reply's list, or null before it landed),
//              answering (the `re` of each answer on its way), refused (why the last answer did not do it)
//   outputs    shown: the name, the sign-in, the mailboxes with their badges, the sends, the waiting ones
//   commands   read(), count(mailbox), readSends(), readPending(), answer(re, yes)
//   services   agent (ctx.agent: call, reflect, on), id, page (ctx.page: onReconnect)
export class MailVM extends ViewModel {
  account = signal(null);
  counts = signal({});
  sends = signal([]);
  pending = signal(null);
  answering = signal([]);
  refused = signal("");
  shown = computed(() => {
    const r = this.account.value;
    if (r === null) return null;
    if (r.failed) return { failed: true, name: this.id };
    const names = Array.isArray(r.mailboxes) ? r.mailboxes : [];
    const counts = this.counts.value;
    return {
      name: r.account || r.id || this.id,
      login: "sign-in: " + (r.login || "none"),
      boxes: names.map((name) => ({ name, ...badgeOf(counts[name]) })),
      sends: this.sends.value.map((s) => ({
        subject: s.subject || "(no subject)",
        when: when(s.ts),
        to: "to " + (s.to || []).join(", ") + " · approved by " + (s.approved_by || "?"),
      })),
      pending: this.pending.value === null ? null : this.pending.value.map((i) => ({ re: "re " + i.re, text: i.text || "" })),
    };
  });
  #gen = 0;

  constructor({ agent, id, page = {} }) {
    super();
    this.agent = agent;
    this.id = id;
    // the page's socket came back: the account, its counts and its sends are read again
    if (typeof page.onReconnect === "function") this.own(page.onReconnect(() => void this.read()));
    this.own(
      agent.on((ev) => {
        const what = rereadOf(ev, this.id);
        if (what === "sends") void this.readSends();
        else if (what === "box") void this.count(ev.mailbox);
        else if (what === "pending") void this.readPending();
      }),
    );
    void this.read();
  }

  /** The account again: its mailboxes (each counted again), its recent sends, the waiting sends. */
  read() {
    const gen = ++this.#gen;
    return this.agent.reflect().then(
      (r) => {
        if (gen !== this.#gen || this.disposed) return;
        const account = r || {};
        batch(() => {
          this.account.value = account;
          this.counts.value = {};
          this.sends.value = recent(account);
        });
        for (const name of Array.isArray(account.mailboxes) ? account.mailboxes : []) void this.count(name);
        void this.readPending();
      },
      () => {
        if (gen === this.#gen && !this.disposed && this.account.value === null) this.account.value = { failed: true };
      },
    );
  }

  /** The recent sends again (a mail was sent); the mailboxes stay as they were. */
  readSends() {
    return this.agent.reflect().then(
      (r) => {
        if (!this.disposed) this.sends.value = recent(r || {});
      },
      () => {},
    );
  }

  /** `mailbox`'s unseen count again; a mailbox this view does not list is not counted. */
  count(mailbox) {
    const names = this.account.value?.mailboxes;
    if (!Array.isArray(names) || !names.includes(mailbox)) return Promise.resolve();
    const gen = this.#gen;
    const set = (v) => {
      if (gen === this.#gen && !this.disposed) this.counts.value = { ...this.counts.value, [mailbox]: v };
    };
    return this.agent.call({ type: "list", mailbox, unseen: true, limit: 100 }).then(
      (r) => set(r && Array.isArray(r.messages) ? r.messages.length : null),
      () => set("down"),
    );
  }

  /** The sends waiting for the person. */
  readPending() {
    return this.agent.call({ type: "inquiries" }).then(
      (r) => {
        if (!this.disposed) this.pending.value = r && Array.isArray(r.inquiries) ? r.inquiries : [];
      },
      () => {},
    );
  }

  /** The person's answer to the waiting send `re`: yes sends the mail, no drops it. One answer at a
   *  time per send; the waiting sends are read again after it. */
  answer(re, yes) {
    if (this.answering.value.includes(re)) return Promise.resolve();
    batch(() => {
      this.answering.value = [...this.answering.value, re];
      this.refused.value = "";
    });
    const settled = (why) => {
      if (this.disposed) return;
      batch(() => {
        this.answering.value = this.answering.value.filter((x) => x !== re);
        if (why) this.refused.value = "re " + re + ": " + why;
      });
      void this.readPending();
    };
    return this.agent.call({ type: "answer_inquiry", re, answer: yes }).then(
      (r) => settled(r && typeof r === "object" && typeof r.error === "string" ? r.error : ""),
      (e) => settled(String((e && e.message) || e)),
    );
  }
}

function recent(r) {
  return Array.isArray(r.recent_sends) ? r.recent_sends.slice().reverse() : [];
}

/** The view: the account, then three sections; each part keeps its `id`. */
export function render(root, vm) {
  const s = vm.shown.value;
  const el = (tag, cls, txt) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (txt !== undefined) e.textContent = txt;
    return e;
  };
  const part = (tag, id, cls, kids = []) => {
    const e = el(tag, cls);
    e.id = id;
    e.append(...kids);
    return e;
  };
  const empty = (t) => el("div", "sub", t);
  const card = (cls, kids) => {
    const c = el("div", cls);
    c.append(...kids);
    return c;
  };
  const row = (a, b) => card("row", [a, b]);
  const sendCard = (x) => card("card", [row(el("span", "", x.subject), el("span", "sub", x.when)), el("div", "sub", x.to)]);
  const answers = (re) => {
    const act = (label, yes) => {
      const b = el("button", "", label);
      b.type = "button";
      b.disabled = vm.answering.value.includes(re);
      b.onclick = () => void vm.answer(re, yes);
      return b;
    };
    return card("acts", [act("Send", true), act("Do not send", false)]);
  };
  // the raw `re` of each waiting send, in the order `s.pending` shows them
  const res = (vm.pending.value || []).map((i) => i.re);
  root.replaceChildren();
  if (s === null || s.failed) {
    root.append(part("h1", "name", "", s === null ? [] : [s.name]), part("div", "login", "sub"), el("h2", "", "Mailboxes"), part("div", "boxes"), el("h2", "", "Waiting for approval"), part("div", "pending"), el("h2", "", "Recent sends (since start)"), part("div", "sends"));
    return;
  }
  root.append(
    part("h1", "name", "", [s.name]),
    part("div", "login", "sub", [s.login]),
    el("h2", "", "Mailboxes"),
    part("div", "boxes", "", s.boxes.length ? s.boxes.map((b) => card("card", [row(el("span", "", b.name), el("span", b.cls, b.text))])) : [empty("no mailbox is allowed")]),
    el("h2", "", "Waiting for approval"),
    part("div", "refused", "err", vm.refused.value ? [vm.refused.value] : []),
    part("div", "pending", "", s.pending === null ? [] : s.pending.length ? s.pending.map((i, n) => card("card warn", [el("div", "mono", i.re), el("pre", "", i.text), answers(res[n])])) : [empty("nothing waiting")]),
    el("h2", "", "Recent sends (since start)"),
    part("div", "sends", "", s.sends.length ? s.sends.map(sendCard) : [empty("nothing sent since start")]),
  );
}

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const root = document.createElement("div");
  ctx.body.appendChild(root);
  const vm = new MailVM({ agent: ctx.agent, id: ctx.id, page: ctx.page });
  const off = view(root, vm, render);
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}
