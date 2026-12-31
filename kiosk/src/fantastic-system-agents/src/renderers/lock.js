// THE LOCK AGENT's renderer: an ES module the canvas page mounts in
// the frame body's shadow root. `ctx.agent.call(payload)` calls one of the agent's own verbs
// (its `VERBS`); `ctx.agent.on(fn)` gets the agent's events (`state`).
// No other target: a renderer reaches its own agent only.
//
// THE LOCK SCREEN is drawn here too: while the agent's state says `locked: true` a cover with a
// PIN box lies over the whole page, and only a state with `locked: false` takes it away. It is on
// `document.body`, not in this view: a view can be hidden, minimised or in a closed column. A page
// can mount this view more than once (the left column and the main pane), so what covers the page
// and hears the person is one `Guard` per agent, shared by its views.
// It is a UI lock, not a security boundary: a script of the page or a program that runs as the
// user is not stopped by it.
import { iconSvg } from "@fantastic/client/face.js";

const STYLE = `
  .view { padding: 14px 16px; font: 13px/1.45 var(--fc-font-family-sans); color: var(--fc-color-text-primary); }
  h2 { margin: 18px 0 4px; font-size: 12px; font-weight: 650; color: var(--fc-color-text-muted); }
  h2:first-child { margin-top: 0; }
  .row { display: flex; align-items: center; gap: 8px; padding: 6px 0; border-bottom: 1px solid var(--fc-color-line-faint); min-width: 0; flex-wrap: wrap; }
  .grow { flex: 1 1 auto; min-width: 0; }
  .dim { color: var(--fc-color-text-muted); font-size: 12px; }
  button { font: inherit; font-size: 12px; color: var(--fc-color-text-primary); background: var(--fc-color-surface-button); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 11px; cursor: pointer; }
  button:hover:not(:disabled) { color: var(--fc-color-text-bright); border-color: var(--fc-color-line-strong); }
  button:disabled { opacity: .45; cursor: default; }
  input { font: inherit; font-size: 12px; color: inherit; background: var(--fc-color-surface-field); border: 1px solid var(--fc-color-line-button); border-radius: var(--fc-radius-control); padding: 4px 8px; min-width: 0; width: 7em; }
  input::placeholder { color: var(--fc-color-text-muted); opacity: 1; }
  :focus-visible { outline: 2px solid var(--fc-color-accent-base); outline-offset: 1px; }
  .empty { color: var(--fc-color-text-muted); padding: 4px 0; }
  .err { color: var(--fc-color-status-error-text); }
  .note { margin-top: 14px; color: var(--fc-color-text-muted); font-size: 12px; }
`;

// the page's colour may let through what is behind the page (the glass skin): black is under it
const COVER_STYLE = `
  dialog { position: fixed; inset: 0; box-sizing: border-box; width: 100vw; height: 100dvh; max-width: none; max-height: none; margin: 0; padding: 24px; border: 0; outline: 0; overflow: auto;
    display: grid; place-content: center; color: var(--fc-color-text-primary); font: 15px/1.45 var(--fc-font-family-sans);
    background: linear-gradient(var(--fc-color-page-bg), var(--fc-color-page-bg)), #000; }
  dialog::backdrop { background: #000; }
  form { display: grid; justify-items: center; gap: 14px; width: min(280px, calc(100vw - 48px)); text-align: center; }
  svg { width: 44px; height: 44px; color: var(--fc-color-text-muted); }
  h1 { margin: 0; font-size: 20px; font-weight: 650; color: var(--fc-color-text-bright); }
  input, button { box-sizing: border-box; width: 100%; height: 44px; font: inherit; border-radius: var(--fc-radius-control); }
  input { padding: 0 12px; text-align: center; font-size: 18px; letter-spacing: .2em; color: var(--fc-color-text-bright); background: var(--fc-color-surface-field); border: 1px solid var(--fc-color-line-strong); }
  input::placeholder { letter-spacing: 0; color: var(--fc-color-text-muted); opacity: 1; }
  button { padding: 0 16px; border: 0; font-weight: 650; color: var(--fc-color-accent-on); background: var(--fc-color-accent-base); cursor: pointer; }
  button:disabled { opacity: .45; cursor: default; }
  input:focus-visible, button:focus-visible { outline: 2px solid var(--fc-color-accent-base); outline-offset: 2px; }
  p { margin: 0; min-height: 2.9em; color: var(--fc-color-status-error-text); }
  p.calm { color: var(--fc-color-text-muted); }
`;

/** A person's input, as the page hears it: what puts the idle lock off. */
const INPUT = ["pointerdown", "pointermove", "wheel", "keydown"];
/** The agent takes `activity` at most this often. */
const ACTIVITY_EVERY_MS = 10_000;
/** What stays inside the cover: the page's own keys and gestures listen on `window`. */
const KEPT = ["keydown", "keyup", "keypress", "pointerdown", "pointerup", "pointermove", "pointerover", "mousedown", "mouseup", "mousemove", "mouseover", "click", "dblclick", "contextmenu", "wheel", "touchstart", "touchmove", "touchend", "paste", "drop", "dragover"];

const WRONG = "Wrong PIN";

/** The refusal of an `unlock`, in the cover's words. */
function saidOf(r) {
  if (r.reason === "wrong_pin") return WRONG;
  if (r.reason === "busy") return "Another PIN is being checked. Try again.";
  if (r.reason === "bad_arg") return "A PIN is 4 to 12 digits";
  return r.error;
}

/** THE COVER: a modal dialog, so it is in the browser's top layer and all behind it is inert (no key, no pointer, no focus).
 *  `unlock(pin)` answers the agent's reply. */
class Cover {
  #host = document.createElement("div");
  #up = true;
  #state = null;
  #said = "";
  #checking = false;
  #second = null;

  constructor(id, unlock) {
    this.#host.dataset.part = "lock-cover";
    this.#host.dataset.agent = id;
    const root = this.#host.attachShadow({ mode: "open" });
    root.innerHTML = `<style>${COVER_STYLE}</style>
      <dialog closedby="none" aria-labelledby="title"><form>
        ${iconSvg("lock")}
        <h1 id="title">Locked</h1>
        <input data-part="lock-pin" type="password" inputmode="numeric" maxlength="12" placeholder="PIN" aria-label="PIN" autocomplete="off" autofocus>
        <button data-part="lock-open" type="submit">Unlock</button>
        <p data-part="lock-says" role="status"></p>
      </form></dialog>`;
    this.dialog = root.querySelector("dialog");
    this.pin = root.querySelector("input");
    this.button = root.querySelector("button");
    this.says = root.querySelector("p");
    root.querySelector("form").addEventListener("submit", (e) => {
      e.preventDefault();
      void this.#try(unlock);
    });
    // Esc asks a dialog to close, and a browser that does not know `closedby` closes it on the second one
    this.dialog.addEventListener("cancel", (e) => e.preventDefault());
    this.dialog.addEventListener("close", () => this.#show());
    // no menu of the browser's own: its Reload shows the page for a moment before the cover is back
    this.#host.addEventListener("contextmenu", (e) => e.preventDefault());
    for (const ev of KEPT) this.#host.addEventListener(ev, (e) => e.stopPropagation(), { passive: true });
    for (const ev of ["keydown", "keyup"]) window.addEventListener(ev, this.#key, true);
    document.body.appendChild(this.#host);
    this.#show();
  }

  #show() {
    if (this.#up && this.#host.isConnected && !this.dialog.open) this.dialog.showModal();
  }

  // a key pressed while nothing has the focus goes to the PIN box, never to the page; a digit always does
  #key = (e) => {
    if (e.key === "Escape" || e.key === "F5" || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r")) e.preventDefault();
    const inside = e.composedPath().includes(this.#host);
    if (!inside) e.stopImmediatePropagation();
    if (e.type === "keydown" && (!inside || /^\d$/.test(e.key))) this.pin.focus();
  };

  async #try(unlock) {
    const pin = this.pin.value;
    if (pin === "" || this.#checking || this.#waits() > 0) return;
    this.pin.value = "";
    this.#checking = true;
    this.#draw();
    const r = await unlock(pin);
    this.#checking = false;
    this.#said = r && r.error ? saidOf(r) : "";
    this.#draw();
    this.pin.focus();
  }

  /** The whole seconds until a PIN is looked at again. */
  #waits() {
    const at = this.#state?.retry_at_ms;
    return at ? Math.max(0, Math.ceil((at - Date.now()) / 1000)) : 0;
  }

  took(state) {
    if (state.failures !== this.#state?.failures) this.#said = "";
    this.#state = state;
    this.#draw();
  }

  #draw() {
    clearTimeout(this.#second);
    if (!this.#up) return;
    const { available, why, failures } = this.#state, wait = this.#waits();
    const wrong = failures > 1 ? `${WRONG}, ${failures} in a row` : failures ? WRONG : "";
    let text = this.#said === WRONG ? wrong || WRONG : this.#said || wrong;
    if (!available) text = `The lock is not available: ${why || "no answer"}`;
    if (wait > 0) text = `${wrong || "Too many wrong PINs"}. Try again in ${wait} s`;
    if (this.#checking) text = "Checking the PIN";
    this.says.textContent = text;
    this.says.classList.toggle("calm", this.#checking);
    this.button.disabled = this.#checking || wait > 0;
    // the seconds are counted only while there is a wait
    if (wait > 0) this.#second = setTimeout(() => this.#draw(), 1000);
  }

  remove() {
    this.#up = false;
    clearTimeout(this.#second);
    for (const ev of ["keydown", "keyup"]) window.removeEventListener(ev, this.#key, true);
    // closed first: the focus goes back to where it was
    this.dialog.close();
    this.#host.remove();
  }
}

/** WHAT THE VIEWS OF ONE LOCK AGENT SHARE on a page: the last state, the cover, the ear for the person's input. */
class Guard {
  state = null;
  #id;
  #call;
  #end;
  #views = 0;
  #heard = 0;
  #cover = null;
  #hears = false;
  #rest = null;

  constructor(ctx, end) {
    this.#id = ctx.id;
    this.#call = ctx.agent.call;
    this.#end = end;
  }

  /** The guard of `ctx`'s agent on this page. */
  static of(ctx) {
    const all = (window[Symbol.for("kiosk-lock")] ??= new Map());
    if (!all.has(ctx.id)) all.set(ctx.id, new Guard(ctx, () => all.delete(ctx.id)));
    return all.get(ctx.id);
  }

  join() {
    this.#views++;
  }

  /** A view went. A locked page stays covered (the view is drawn anew, or another shows it), unless the agent itself is gone. */
  leave(gone) {
    this.#views--;
    if (gone) this.#uncover();
    if (this.#views === 0 && this.#cover === null) {
      this.#hear(false);
      clearTimeout(this.#rest);
      this.#end();
    }
  }

  /** The agent's event. */
  heard(state) {
    this.#heard++;
    this.#took(state);
  }

  /** Call the agent and take the state it answers, unless an event told a newer one meanwhile. */
  async ask(payload) {
    const at = this.#heard;
    const r = await this.#call(payload);
    if (at === this.#heard && r && typeof r.locked === "boolean") this.#took(r);
    return r;
  }

  #took(state) {
    this.state = state;
    if (state.locked) {
      this.#cover ??= new Cover(this.#id, (pin) => this.ask({ type: "unlock", pin }));
      this.#cover.took(state);
    } else {
      this.#uncover();
    }
    this.#listen();
  }

  #uncover() {
    this.#cover?.remove();
    this.#cover = null;
    if (this.#views === 0) this.#end();
  }

  // THE PERSON'S INPUT, for the idle lock: heard only while that lock is on, and not for 10 s after each `activity`
  #listen() {
    const s = this.state;
    this.#hear(this.#views > 0 && s.available && !s.locked && s.has_pin && s.auto_lock_min > 0 && this.#rest === null);
  }

  #hear(on) {
    if (on === this.#hears) return;
    this.#hears = on;
    for (const ev of INPUT) {
      if (on) window.addEventListener(ev, this.#input, { capture: true, passive: true });
      else window.removeEventListener(ev, this.#input, { capture: true });
    }
  }

  #input = (e) => {
    if (!e.isTrusted) return;
    this.#rest = setTimeout(() => {
      this.#rest = null;
      this.#listen();
    }, ACTIVITY_EVERY_MS);
    this.#hear(false);
    void this.#call({ type: "activity" });
  };
}

export function mount(ctx) {
  const style = document.createElement("style");
  style.textContent = STYLE;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = `
  <h2>Lock</h2>
  <div id="line" class="row"></div>
  <h2>PIN</h2>
  <div id="pin"></div>
  <h2>Auto-lock</h2>
  <div id="auto" class="row"></div>
  <div id="err" class="err"></div>
  <div class="note">A kiosk UI lock, not a security boundary: a program already running as the user is not stopped by it.</div>
  `;
  const $ = (id) => ctx.root.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
  const send = async (msg) => { const r = await ctx.agent.call(msg); $("err").textContent = r && r.error ? r.error : ""; };
  let held = null;
  // a redraw would wipe a PIN being typed: wait for the box to lose focus
  function draw(st) {
    if (!st) return;
    if (ctx.root.activeElement && ctx.root.activeElement.tagName === "INPUT") { held = st; return; }
    held = null;
    if (!st.available) {
      $("line").innerHTML = `<span class="empty">${esc(st.why || "not available")}</span>`;
      $("pin").innerHTML = "";
      $("auto").innerHTML = "";
      return;
    }
    $("line").innerHTML = `<b class="grow">${st.locked ? "locked" : "unlocked"}</b>` +
      (st.failures ? `<span class="dim">${st.failures} wrong PIN${st.failures === 1 ? "" : "s"}</span>` : "") +
      `<button id="lock"${st.has_pin ? "" : " disabled"} title="${st.has_pin ? "" : "set a PIN first"}">lock now</button>`;
    $("lock").onclick = () => send({ type: "lock" });
    $("pin").innerHTML = st.has_pin
      ? `<div class="row"><input id="old" type="password" inputmode="numeric" placeholder="PIN" autocomplete="off"><input id="new" type="password" inputmode="numeric" placeholder="new PIN" autocomplete="off"><button id="change">change</button><button id="clear">clear</button></div>`
      : `<div class="row"><input id="new" type="password" inputmode="numeric" placeholder="new PIN" autocomplete="off"><button id="change">set PIN</button></div><div class="dim">4 to 12 digits</div>`;
    const take = (id) => { const el = $(id); const v = el ? el.value : ""; if (el) el.value = ""; return v; };
    $("change").onclick = () => { const old = take("old"), nu = take("new"); send(st.has_pin ? { type: "set_pin", old, new: nu } : { type: "set_pin", new: nu }); };
    if (st.has_pin) $("clear").onclick = () => send({ type: "clear_pin", pin: take("old") });
    $("auto").innerHTML = `<span class="grow">lock after</span><input id="min" type="number" min="0" max="1440" value="${st.auto_lock_min}"><span class="dim">min (0: off)</span><button id="set">set</button>`;
    $("set").onclick = () => send({ type: "set_auto_lock", minutes: Number($("min").value) });
  }
  ctx.root.addEventListener("focusout", () => setTimeout(() => { if (held) draw(held); }, 0));

  const guard = Guard.of(ctx);
  guard.join();
  const read = async () => { const r = await guard.ask({ type: "state" }); draw(guard.state ?? { available: false, why: r?.error }); };
  const off = ctx.agent.on((ev) => {
    // a call of the verb `state` is heard too: it carries none
    if (!ev || ev.type !== "state" || !ev.state) return;
    guard.heard(ev.state);
    draw(ev.state);
  });
  // what changed while the socket was down was not heard
  const offBack = ctx.page.onReconnect(() => void read());
  void read();
  return () => {
    off();
    offBack();
    guard.leave(ctx.agent.gone());
  };
}
