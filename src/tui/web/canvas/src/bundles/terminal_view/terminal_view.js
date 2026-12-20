import { setRenderer } from "./renderer.js";
import { readShell } from "../shell.js";
import { effect } from "../../client/vm.js";
import { TerminalVM, termLook } from "./terminal_vm.js";
import { tint, tok } from "../skin/css.js";

// THE PAGE'S TERMINAL SERVICE, THE VIEW (`ctx.page.terminal(ctx)`, waves §7; #1100): the state and
// the rules are `TerminalVM` (`terminal_vm.js`); this file draws it with xterm and calls its
// commands. An exec agent's
// renderer (`export const mount = ctx => ctx.page.terminal(ctx)`) gets the page's
// xterm in its shadow root, drawn with the page's ONE shared WebGL context and
// glyph atlas (`vendor-src/addon-webgl`) or xterm's own DOM renderer, as the
// canvas's `terminal_renderer` says. Its I/O is the exec agent's own verbs
// (`start write ack resize status output paste_image`) and `ctx.agent.on` (`output`,
// `job_done`, `last_cmd`). VSCode-style flow control (ack), binary image paste,
// no-reflow resize, explicit autoscroll. The frame body (the shadow host) carries
// `.xterm` (the terminal) and `data-renderer` (what draws it), for probes.
//
// NOTHING STARTS ON ITS OWN (`last_cmd.js`): a terminal this page placed just now
// starts its program; any other with no live job waits STOPPED for the human's ▶.

/** The parts the terminal draws (`data-part`, #921). */
export const PARTS = ["terminal", "terminal-input", "terminal-stopped", "terminal-start", "terminal.again", "terminal.auto", "terminal.last"];

/** The terminal's own CSS, inside the frame's shadow root (the page's CSS stops at it). */
export const TERM_CSS = `
  :host(:not(:hover)) .xterm .scrollbar,
  :host(:not(:hover)) .xterm-decoration-overview-ruler { display: none; }
  .term-host { position: absolute; inset: 0; }
  .term-last { position: absolute; top: 6px; right: 14px; z-index: 3; display: flex; align-items: center; gap: 6px;
    max-width: calc(100% - 40px); padding: 2px 4px 2px 8px; border-radius: ${tok("radius.control")}; background: ${tok("color.surface.badge")};
    border: 1px solid ${tint("color.ink", 8)}; font: 11px ${tok("font.family.mono")}; color: ${tint("color.ink", 55)};
    pointer-events: none; }
  .term-last[hidden] { display: none; }
  .term-last .cmd { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .term-last .cmd::before { content: "↺ "; opacity: .6; }
  /* left of xterm's scrollbar (14px, inside the terminal's 14px right padding): shown, it takes
     the clicks over it */
  .term-auto { position: absolute; bottom: 6px; right: 28px; z-index: 3; cursor: pointer; padding: 1px 6px; border-radius: ${tok("radius.control")};
    background: ${tok("color.surface.badge")}; color: ${tint("color.ink", 55)}; font: 12px ${tok("font.family.mono")}; }
  .term-auto.active { color: ${tok("color.text.bright")}; background: ${tint("color.accent.base", 22)}; }
  .term-stopped { position: absolute; inset: 0; z-index: 4; display: flex; align-items: center; justify-content: center;
    background: ${tok("color.surface.veil")}; backdrop-filter: blur(${tok("blur.veil")}); }
  .term-stopped[hidden] { display: none; }
  .term-stopped .box { max-width: 80%; padding: 14px 16px; border-radius: ${tok("radius.panel")}; background: ${tok("color.surface.raised")};
    border: 1px solid ${tint("color.ink", 10)}; color: ${tok("color.terminal.fg")}; font: 12.5px/1.4 ${tok("font.family.sans")}; text-align: center; }
  .term-stopped .title { font-weight: 650; font-size: 13.5px; margin-bottom: 4px; }
  .term-stopped .note { color: ${tint("color.terminal.fg", 62)}; margin-bottom: 10px; }
  .term-stopped .row { display: flex; gap: 8px; justify-content: center; flex-wrap: wrap; }
  .term-stopped button { font: 600 12px ${tok("font.family.mono")}; color: ${tok("color.status.ok-on")}; background: ${tok("color.status.ok")}; border: 0;
    border-radius: ${tok("radius.control")}; padding: 5px 12px; cursor: pointer; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .term-stopped button:hover { background: ${tok("color.status.ok-hover")}; }
  .term-stopped button[hidden] { display: none; }
`;

/** The page's xterm css (`index.html` links it in <head>; the page's scripts run after it has
 *  loaded), as text for a shadow root. */
const xtermCss = () => {
  if (typeof document === "undefined") return "";
  const sheet = document.querySelector('link[data-fantastic-vendor="xterm"]')?.sheet;
  return sheet ? [...sheet.cssRules].map((r) => r.cssText).join("\n") : "";
};

/** Mount the page's terminal for exec agent `ctx.id` into `ctx.body`; the unmount. */
export function mountTerminal(ctx, env) {
  let off = null;
  let gone = false;
  void startTerminal(ctx, env).then(
    (u) => {
      if (gone) u();
      else off = u;
    },
    (e) => {
      console.error(`[terminal] ${ctx.id}: ${e.message}`);
      ctx.body.textContent = `terminal: ${e.message}`;
    },
  );
  return () => {
    gone = true;
    off?.();
  };
}

async function startTerminal(ctx, env) {
  const frameBody = ctx.root.host;
  const style = document.createElement("style");
  style.textContent = xtermCss() + TERM_CSS;
  ctx.root.prepend(style);
  const mount = document.createElement("div");
  mount.className = "term-host";
  ctx.body.appendChild(mount);

  // the vendored UMD bundles set globalThis.Terminal / globalThis.FitAddon.FitAddon
  await import("@xterm/xterm");
  await import("@xterm/addon-fit");
  const g = globalThis;
  const TerminalCtor = g.Terminal;
  const FitAddonCtor = g.FitAddon?.FitAddon;
  if (typeof TerminalCtor !== "function") throw new Error("the vendored xterm set no globalThis.Terminal");
  if (typeof FitAddonCtor !== "function") throw new Error("the vendored addon-fit set no globalThis.FitAddon.FitAddon");
  const placed = await env.placed(ctx.id);
  const where = { shell: readShell(), ua: navigator.userAgent };
  const look = termLook(env.skin.skin.value);
  const term = new TerminalCtor({
    cursorBlink: true,
    fontSize: 13,
    fontFamily: look.fontFamily,
    allowTransparency: true,
    reflowOnResize: false, // freeze old lines; new output wraps at current width
    theme: look.theme,
  });
  const fit = new FitAddonCtor();
  term.loadAddon(fit);
  term.open(mount);
  // the padding goes on the TERMINAL element: the fit addon subtracts only its own
  // padding (xterm.js #1283)
  const xtEl = term.element;
  if (xtEl) {
    xtEl.style.padding = "6px 14px 6px 8px";
    xtEl.style.boxSizing = "border-box";
    xtEl.style.height = "100%";
  }
  // the frame's terminal, for a probe that reads what it shows (E65/E66)
  frameBody.xterm = term;
  // the parts a test addresses (#921): the terminal and the textarea xterm reads keys from
  mount.dataset["part"] = "terminal";
  term.textarea?.setAttribute("data-part", "terminal-input");

  // autoscroll: explicit, once per frame
  let scrollQueued = false;
  let vm;
  const scrollSoon = () => {
    if (!vm.autoscroll.peek() || scrollQueued) return;
    scrollQueued = true;
    requestAnimationFrame(() => {
      scrollQueued = false;
      if (vm.autoscroll.peek()) term.scrollToBottom();
    });
  };
  vm = new TerminalVM({
    agent: ctx.agent,
    id: ctx.id,
    env,
    where,
    placed,
    size: { cols: term.cols, rows: term.rows },
    screen: {
      write: (d, done) =>
        term.write(d, () => {
          done?.();
          scrollSoon();
        }),
      reset: () => term.reset(),
    },
  });
  const fonts = document.fonts;
  if (fonts?.ready) {
    try {
      await fonts.ready;
    } catch {
      /* measure with what's resolved */
    }
  }

  // THE LAST LAUNCHED COMMAND and the STOPPED overlay
  const bar = document.createElement("div");
  bar.className = "term-last";
  bar.innerHTML = `<span class="cmd" data-part="terminal.last"></span>`;
  ctx.body.appendChild(bar);
  const over = document.createElement("div");
  over.className = "term-stopped";
  over.dataset["part"] = "terminal-stopped";
  over.innerHTML = `<div class="box"><div class="title"></div><div class="note"></div><div class="row"><button class="start">▶ start</button><button class="again"></button></div></div>`;
  over.querySelector(".title").textContent = vm.words.title;
  over.querySelector(".note").textContent = vm.words.note;
  over.querySelector(".start").dataset["part"] = "terminal-start";
  over.querySelector(".again").dataset["part"] = "terminal.again";
  ctx.body.appendChild(over);
  // autoscroll, a chip on the terminal itself (the frame's head stays the canvas's)
  const auto = document.createElement("span");
  auto.className = "term-auto";
  auto.textContent = "↧";
  auto.title = "autoscroll to bottom on output";
  auto.dataset["part"] = "terminal.auto";
  auto.addEventListener("click", (e) => {
    e.stopPropagation();
    vm.toggleAuto();
  });
  ctx.body.appendChild(auto);

  const tightFit = () => {
    try {
      fit.fit();
      term.refresh(0, term.rows - 1);
      if (vm.autoscroll.peek()) term.scrollToBottom();
    } catch {
      /* layout still settling */
    }
  };
  // the terminal's skin and the renderer the canvas chose; both again when either changes
  // (the first draw of the renderer needs no refit: the layout is not settled yet)
  let drawn = false;
  let first = Promise.resolve();
  let said = null;
  const offLook = effect(() => {
    const now = vm.look.value;
    if (JSON.stringify(term.options.theme) !== JSON.stringify(now.theme)) term.options.theme = now.theme;
    if (term.options.fontFamily !== now.fontFamily) term.options.fontFamily = now.fontFamily;
  });
  const offRenderer = effect(() => {
    const r = vm.renderer.value;
    if (r.error !== undefined) {
      if (said === r.error) return;
      said = r.error;
      console.error(`[terminal] ${r.error}`);
      term.write(`\r\n[${r.error}]\r\n`);
      return;
    }
    said = null;
    const refit = drawn;
    drawn = true;
    const set = setRenderer(term, frameBody, r.mode);
    if (!refit) first = set;
    void set.then(() => {
      if (!refit) return;
      term.refresh(0, term.rows - 1);
      tightFit();
    });
  });
  const offStatus = effect(() => {
    const s = vm.shape.value;
    bar.hidden = s.bar.hidden;
    const c = bar.querySelector(".cmd");
    c.textContent = s.bar.text;
    c.title = s.bar.title;
    over.hidden = s.overlay.hidden;
    const again = over.querySelector(".again");
    again.hidden = s.overlay.againHidden;
    again.textContent = s.overlay.againText;
    again.title = s.overlay.againTitle;
  });
  const offAuto = effect(() => {
    auto.classList.toggle("active", vm.autoscroll.value);
    scrollSoon();
  });

  const io = new IntersectionObserver((es) => vm.visible(es.some((x) => x.isIntersecting)));
  io.observe(frameBody);

  // THE INPUT BOX holds nothing typed (a text service could hand the line back)
  const box = term.textarea;
  let composing = false;
  if (box) {
    box.setAttribute("writingsuggestions", "false");
    box.setAttribute("autocomplete", "off");
    box.addEventListener("compositionstart", () => (composing = true));
    box.addEventListener("compositionend", () => (composing = false));
  }
  term.onData((data) => {
    vm.input(data);
    if (box) setTimeout(() => !composing && (box.value = ""), 0);
  });
  term.onResize(({ cols, rows }) => vm.resize(cols, rows));

  // an image paste → its bytes to the exec agent (a binary frame); text paste is xterm's
  const onPaste = async (ev) => {
    for (const it of ev.clipboardData?.items ?? []) {
      if (it.kind !== "file" || !it.type.startsWith("image/")) continue;
      ev.preventDefault();
      const file = it.getAsFile();
      if (!file) return;
      await vm.pasteImage(it.type, new Uint8Array(await file.arrayBuffer()));
      return;
    }
  };
  const pasteEar = (ev) => void onPaste(ev);
  mount.addEventListener("paste", pasteEar);

  let roTimer;
  // a COALESCING debounce: the first callback after a quiet period arms a fixed timer
  const ro = new ResizeObserver(() => {
    if (roTimer) return;
    roTimer = setTimeout(() => {
      roTimer = undefined;
      requestAnimationFrame(tightFit);
    }, 80);
  });
  ro.observe(mount);
  tightFit();

  // ▶ and the re-attach take turns; a ▶ the dropping socket cut off goes again (`turns.js`, #1108)
  over.querySelector(".start").addEventListener("click", (e) => {
    e.stopPropagation();
    void vm.start(false);
  });
  over.querySelector(".again").addEventListener("click", (e) => {
    e.stopPropagation();
    void vm.start(true);
  });
  await first;
  await vm.open();

  return () => {
    offLook();
    offRenderer();
    offStatus();
    offAuto();
    vm.dispose();
    io.disconnect();
    clearTimeout(roTimer);
    ro.disconnect();
    mount.removeEventListener("paste", pasteEar);
    delete frameBody.xterm;
    term.dispose();
    style.remove();
    bar.remove();
    over.remove();
    auto.remove();
    mount.remove();
  };
}
