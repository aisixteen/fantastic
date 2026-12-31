import { ViewModel, computed, signal, view } from "./vm.js";
import { wasCut } from "./ws.js";

// WHAT THE SMALL VIEW OF AN AGENT IS MADE OF (#1460): the reading of its reflect, and the few shapes it is drawn
// with. A bundle's renderer imports it as `@fantastic/client/agent_view.js`:
//
//   import { ReadingVM, facts, head, mountView, rights, rightsOf, section } from "@fantastic/client/agent_view.js";
//
//   // pure, unit tested: what the view shows of a reflect
//   export const shapeOf = (r) => ({ address: String(r.url ?? ""), rights: rightsOf(r.can) });
//
//   // what is shown, as nodes
//   const draw = (s) => [
//     head({ title: s.address, pills: [{ key: "state", text: "ready", tone: "ok" }] }),
//     facts([{ key: "address", label: "Address", value: s.address }]),
//     section({ key: "rights", title: "Rights", count: s.rights.length }, rights(s.rights)),
//   ];
//
//   export const mount = (ctx) => mountView(ctx, new ReadingVM(ctx, { shape: shapeOf, events: ["tools_listed"] }), draw);
//
// THE READING: `ReadingVM` reads the reflect at `start()` (`mountView` calls it), and again
//   - on the agent's own events named in `events` (a watcher also hears a copy of each CALL to the agent, by its
//     verb: name events, never verbs the view calls);
//   - when the agent's record changed: its parent's `agent_updated` (heard where the page may watch the parent);
//   - when the page's socket is back.
// One read is on its way at a time, and one more follows when something was heard meanwhile. No timer. A view that
// asks another verb than reflect gives its own `ask`; one with more state extends the class and calls `super.start()`.
//
// THE DRAWING: `draw(shown, vm)` answers the nodes, made anew each time. `settle` takes only what differs into the
// page, so the focus, the scroll and a press stay where they are, and the same reading draws nothing.
//   A CONTROL has a `part` (`el("button", { part: "entry:" + path, onclick })`) of its own in the view, and its handler
//   uses what the part names and the view-model, nothing else of that drawing: the first element made is the one kept.
//   A refused reading is drawn by `mountView` itself; `draw` is called with a reading only.
//
// Text goes in as text, never as markup. Colours, radii, shadows and fonts are the skin's (`--fc-…`). `extra` CSS of a
// view comes after this one's, its classes its own.

/** The parts the shapes carry (`data-part`), for the tests' driver (`e2e/src/ui/facts.rs`). */
export const PARTS = ["agent-view", "view-title", "pill:", "fact:", "section:", "section-count", "right:", "view-empty", "view-refused"];

// ─── pure ───────────────────────────────────────────────────────────────────

/** `v` when it is an object with keys, else an empty one. */
export const dictOf = (v) => (v !== null && typeof v === "object" && !Array.isArray(v) ? v : {});

/** The strings of list `v`. */
export const stringsOf = (v) => (Array.isArray(v) ? v.filter((x) => typeof x === "string") : []);

/** Why `reply` is no reading: the refusal's own words with its hint; "" when it is one. */
export function refusalOf(reply) {
  if (reply === null || typeof reply !== "object") return "no answer";
  const e = reply["error"];
  if (e === undefined || e === null) return "";
  const hint = typeof reply["hint"] === "string" ? reply["hint"] : "";
  return [typeof e === "string" ? e : JSON.stringify(e), hint].filter((s) => s !== "").join(" — ");
}

const every = (names) => (names.includes("*") ? ["everything"] : names);
/** A line's list: names, or the one name `*`. */
const named = (v) => every(typeof v === "string" ? [v] : stringsOf(v));

/** THE RIGHTS AN AGENT HOLDS, one entry per agent its `can` names, in its order: what it may call there, which record
 *  fields it may set, which kinds of agent it may create. `*` reads "everything". */
export function rightsOf(can) {
  return Object.entries(dictOf(can)).map(([target, line]) => {
    const l = dictOf(line);
    const what = dictOf(l["create"])["what"];
    return {
      target: target === "$parent" ? "its parent" : target,
      call: named(l["call"]),
      update: named(l["update"]),
      create: typeof what === "string" ? named(what) : every(Object.keys(dictOf(what))),
    };
  });
}

// ─── the reading ────────────────────────────────────────────────────────────

/** `ask()` read into `take(reply)`: `read()` asks now, or once more after the answer that is on its way; `anew()` asks
 *  now and drops that answer (the socket that carried it is gone). A rejected ask is an `{error}`; an answer the socket
 *  cut off is not taken (ask `anew` when it is back). Both resolve when nothing is on its way any more. */
export function reader(ask, take) {
  let latest = 0;
  let going = null;
  let again = false;
  const anew = () => {
    const mine = ++latest;
    again = false;
    going = ask()
      .catch((e) => ({ error: String(e?.message ?? e) }))
      .then((reply) => {
        if (mine !== latest) return going;
        going = null;
        if (!wasCut(reply)) take(reply);
        return again ? anew() : undefined;
      });
    return going;
  };
  const read = () => {
    if (going === null) return anew();
    again = true;
    return going;
  };
  return { read, anew };
}

//   inputs     reply (the last reading; null: none, or it was refused), why (why it was refused; "")
//   outputs    shown (`shape(reply)`; null with no reading)
//   commands   start(), read()
//   services   agent (ctx.agent: call, reflect, on), page (ctx.page: watch, onReconnect)
export class ReadingVM extends ViewModel {
  reply = signal(null);
  why = signal("");
  shown = computed(() => (this.reply.value === null ? null : this.shape(this.reply.value)));

  /** `ctx` is the renderer's own. `shape`: what is shown of a reply; `args`: the reflect's own flags; `events`: the types
   *  of the agent's events that read again; `ask`: what is read, when it is not the reflect. */
  constructor({ id, agent, page = {}, reflect = null }, { shape = (r) => r, args = {}, events = [], ask = () => agent.reflect(args) } = {}) {
    super();
    this.id = id;
    this.agent = agent;
    this.page = page;
    this.parent = dictOf(reflect)["parent_id"];
    this.shape = shape;
    this.events = events;
    this.reading = reader(ask, (r) => {
      if (!this.disposed) this.took(r);
    });
  }

  /** Follow the agent, then read it. */
  start() {
    this.own(
      this.agent.on((ev) => {
        if (this.events.includes(ev?.type)) void this.read();
      }),
    );
    if (typeof this.parent === "string" && typeof this.page.watch === "function") {
      this.own(
        this.page.watch(this.parent, (ev) => {
          if (ev?.type === "agent_updated" && ev.id === this.id) void this.read();
        }),
      );
    }
    if (typeof this.page.onReconnect === "function") this.own(this.page.onReconnect(() => void this.reading.anew()));
    return this.read();
  }

  read() {
    return this.reading.read();
  }

  /** An answer came: a reading, or a refusal, which takes the last reading away. */
  took(reply) {
    const why = refusalOf(reply);
    this.why.value = why;
    const next = why === "" ? reply : null;
    if (JSON.stringify(next) !== JSON.stringify(this.reply.peek())) this.reply.value = next;
  }
}

// ─── the shapes ─────────────────────────────────────────────────────────────

/** An element: `class` and `part` (its `data-part`), `on…` a listener, any other key an attribute (null, undefined and
 *  false: none; true: an empty one). `kids`: nodes and texts, lists of them, null for none. */
export function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === null || v === undefined || v === false) continue;
    if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k === "part" ? "data-part" : k, v === true ? "" : String(v));
  }
  e.append(...kids.flat(Infinity).filter((k) => k !== null && k !== undefined));
  return e;
}

/** The first line of a view: what this agent is about (`title`: an address, a folder, a model), a line under it (`sub`)
 *  and its pills. It is not the agent's name: the head over the view has that. */
export const head = ({ title, sub = "", pills: marks = [] }) =>
  el("header", { class: "av-head" }, el("div", { class: "av-who" }, el("h2", { part: "view-title" }, title), sub === "" ? null : el("p", { class: "av-sub" }, sub)), marks.length === 0 ? null : pills(marks));

/** A row of pills: `{key, text, tone?}` each, `tone` ok | warn | error (none: plain). A tone is never the only sign: the
 *  text says it too. */
export const pills = (items) => el("div", { class: "av-pills" }, items.map((p) => el("span", { class: `av-pill ${p.tone ?? ""}`.trim(), part: `pill:${p.key}` }, p.text)));

/** A path or an address as a fact's value: a line of it ends after a `/` where one is near. */
export const pathText = (text) => text.split(/(?<=\/)/).flatMap((piece, i) => (i === 0 ? [piece] : [el("wbr"), piece]));

/** Rows of facts: `{key, label, value}` each; `value` a text (as it is typed: `mono`, unless `plain`), or nodes. */
export const facts = (rows) =>
  el("dl", { class: "av-card av-facts" }, rows.map((f) => el("div", { class: "av-fact" }, el("dt", {}, f.label), el("dd", { class: f.plain === true ? null : "mono", part: `fact:${f.key}` }, f.value))));

/** A titled part of the view, with how many things it holds. */
export const section = ({ key, title, count = null }, ...kids) =>
  el("section", { part: `section:${key}` }, el("h3", {}, title, count === null ? null : el("span", { class: "av-count", part: "section-count" }, String(count))), ...kids);

/** The rights of `rightsOf`, by agent. */
export function rights(list) {
  if (list.length === 0) return empty("It holds no right on another agent.");
  const line = (word, names) => (names.length === 0 ? null : el("div", { class: "av-line" }, el("span", { class: "av-word" }, word), el("span", { class: "av-names" }, names.map((n) => el("span", { class: "av-pill" }, n)))));
  return el("dl", { class: "av-card av-facts" }, list.map((r) => el("div", { class: "av-fact" }, el("dt", { class: "mono" }, r.target), el("dd", { part: `right:${r.target}` }, line("may call", r.call), line("may set", r.update), line("may create", r.create)))));
}

/** Nothing to show, in a sentence that says what it means. */
export const empty = (text) => el("p", { class: "av-empty", part: "view-empty" }, text);

/** What could not be read or done (`title`), and the refusal's own words. */
export const refused = (title, why) => el("div", { class: "av-refused", part: "view-refused", role: "status" }, el("b", {}, title), why);

const partOf = (n) => (n.nodeType === 1 ? n.getAttribute("data-part") : null);
const alike = (a, b) => a !== undefined && a.nodeName === b.nodeName && partOf(a) === partOf(b);

/** `was` made to show what `kid` shows. */
function take(was, kid) {
  if (was.nodeType !== 1) {
    if (was.data !== kid.data) was.data = kid.data;
    return;
  }
  for (const name of was.getAttributeNames()) if (!kid.hasAttribute(name)) was.removeAttribute(name);
  for (const name of kid.getAttributeNames()) if (was.getAttribute(name) !== kid.getAttribute(name)) was.setAttribute(name, kid.getAttribute(name));
  settle(was, [...kid.childNodes]);
}

/** `parent` made to hold `kids`: an element there of the same kind and `part` is kept and only what differs in it is
 *  written (one with a part wherever it stands, one without at its place); the others go, the new ones come. */
export function settle(parent, kids) {
  const old = [...parent.childNodes];
  const byPart = new Map(old.filter((n) => partOf(n) !== null).map((n) => [partOf(n), n]));
  const next = kids.map((kid, i) => {
    const was = partOf(kid) === null ? old[i] : byPart.get(partOf(kid));
    if (!alike(was, kid)) return kid;
    take(was, kid);
    return was;
  });
  const stays = new Set(next);
  for (const n of old) if (!stays.has(n)) n.remove();
  next.forEach((n, i) => {
    if (parent.childNodes[i] !== n) parent.insertBefore(n, parent.childNodes[i] ?? null);
  });
}

/** THE MOUNT of a small view: `vm` a `ReadingVM`, `draw(shown, vm)` its nodes, `extra` its own CSS. Returns the unmount. */
export function mountView(ctx, vm, draw, extra = "") {
  const style = el("style", {}, CSS + extra);
  ctx.root.appendChild(style);
  const root = el("div", { class: "av", part: "agent-view" });
  ctx.body.appendChild(root);
  const off = view(root, vm, () => {
    const [why, shown] = [vm.why.value, vm.shown.value];
    if (why !== "") settle(root, [refused("This agent could not be read.", why)]);
    else settle(root, shown === null ? [] : draw(shown, vm).flat(Infinity).filter((n) => n !== null));
  });
  void vm.start();
  return () => {
    off();
    vm.dispose();
    root.remove();
    style.remove();
  };
}

const CSS = `
.view{scrollbar-width:thin;scrollbar-color:var(--fc-color-line-strong) transparent}
.av,.av *{box-sizing:border-box}
.av{min-height:100%;padding:16px;display:flex;flex-direction:column;gap:16px;color:var(--fc-color-text-primary);font:13px/1.5 var(--fc-font-family-sans)}
.av h2,.av h3,.av p,.av dl,.av dd,.av ul{margin:0;padding:0}
.av .mono{font-family:var(--fc-font-family-mono);font-size:12px}
.av-head{display:flex;flex-wrap:wrap;align-items:center;gap:8px 16px}
.av-who{flex:1 1 180px;min-width:0}
.av h2{font-size:16px;font-weight:650;line-height:1.35;color:var(--fc-color-text-bright);overflow-wrap:anywhere}
.av-sub{color:var(--fc-color-text-muted);overflow-wrap:anywhere}
.av h3{display:flex;align-items:center;gap:8px;margin-bottom:8px;font-size:12px;font-weight:600;color:var(--fc-color-text-muted)}
.av-count{padding:0 7px;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);font-size:11px;line-height:18px;font-variant-numeric:tabular-nums}
.av-pills,.av-line{display:flex;flex-wrap:wrap;align-items:center;gap:6px}
.av-line{flex-wrap:nowrap;align-items:flex-start}
.av-line+.av-line{margin-top:6px}
.av-names{display:flex;flex-wrap:wrap;gap:6px;min-width:0}
.av-word{flex:none;min-width:62px;padding-top:2px;color:var(--fc-color-text-muted);font:12px/1.5 var(--fc-font-family-sans)}
.av-pill{max-width:100%;padding:1px 10px;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);color:var(--fc-color-text-primary);font:12px/20px var(--fc-font-family-mono);overflow-wrap:anywhere}
.av-pill.ok,.av-pill.warn,.av-pill.error{font-family:var(--fc-font-family-sans);font-weight:600}
.av-pill.ok::before,.av-pill.warn::before,.av-pill.error::before{content:"";display:inline-block;width:7px;height:7px;margin-right:7px;border-radius:50%;background:currentColor;vertical-align:1px}
.av-pill.ok::before{background:var(--fc-color-status-ok)}
.av-pill.warn::before{background:var(--fc-color-status-warn)}
.av-pill.error::before{background:var(--fc-color-status-error)}
.av-card{border-radius:var(--fc-radius-card);background:var(--fc-color-surface-bubble);box-shadow:var(--fc-shadow-bubble)}
.av-fact{display:flex;flex-wrap:wrap;align-items:baseline;gap:2px 16px;padding:9px 14px}
.av-fact+.av-fact{border-top:1px solid var(--fc-color-line-faint)}
.av-fact dt{flex:0 0 112px;color:var(--fc-color-text-muted);overflow-wrap:anywhere}
.av-fact dt.mono{flex-basis:150px;color:var(--fc-color-text-primary)}
.av-fact dd{flex:1 1 170px;min-width:0;overflow-wrap:anywhere}
.av-empty{color:var(--fc-color-text-muted)}
.av-refused{padding:12px 14px;border-radius:var(--fc-radius-card);background:var(--fc-color-status-error-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-error-line);overflow-wrap:anywhere}
.av-refused b{display:block;font-weight:600;color:var(--fc-color-text-bright)}
.av button{font:inherit;color:inherit;cursor:pointer;border:0;background:transparent}
.av button.av-do{padding:4px 12px;border-radius:var(--fc-radius-control);background:var(--fc-color-surface-button);box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.av button.av-do:hover{box-shadow:inset 0 0 0 1px var(--fc-color-line-strong)}
.av button:focus-visible,.av a:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:2px}
`;
