import { resolveRenderer, setRenderer } from "./renderer.ts";
import { readShell } from "../shell.ts";
import { attach as attachTo, launched, pressed, runLine, shortCmd, stoppedText } from "./last_cmd.ts";
import type { TermState } from "./last_cmd.ts";
import { coveredBy, earlyPlan, runEarly } from "./early.ts";
import { cutOff, turns } from "./turns.ts";
import type { Started } from "./turns.ts";
import { skinNow } from "../skin/apply.ts";
import { tint, tok } from "../skin/css.ts";
import { xtermColor } from "../skin/tokens.ts";
import type { ColorValue, CompiledSkin } from "../skin/tokens.ts";
import type { RendererCtx, Unmount } from "../../client/renderers.ts";

/** A skin's xterm theme and font: `color.terminal.*` (#rrggbb, or #rrggbbaa
 *  below alpha 1 — the background stays `#00000000`) and `font.family.terminal`. */
export function termLook(skin: CompiledSkin): { theme: { background: string; foreground: string; cursor: string }; fontFamily: string } {
  const c = (p: string): string => xtermColor(skin.values.get(p) as ColorValue);
  return {
    theme: { background: c("color.terminal.bg"), foreground: c("color.terminal.fg"), cursor: c("color.terminal.cursor") },
    fontFamily: skin.css.get("font.family.terminal")!,
  };
}

// THE PAGE'S TERMINAL SERVICE (`ctx.page.terminal(ctx)`, waves §7): an exec agent's
// renderer (`export const mount = ctx => ctx.page.terminal(ctx)`) gets the page's
// xterm in its shadow root, drawn with the page's ONE shared WebGL context and
// glyph atlas (`vendor-src/addon-webgl`) or xterm's own DOM renderer, as the
// canvas's `terminal_renderer` says. Its I/O is the exec agent's own verbs
// (`start write ack resize status output paste_image`) and `ctx.agent.on` (`output`,
// `job_done`, `last_cmd`). VSCode-style flow control (ack), binary image paste,
// no-reflow resize, explicit autoscroll. The frame body (the shadow host) carries
// `.xterm` (the terminal) and `data-renderer` (what draws it), for probes.
//
// NOTHING STARTS ON ITS OWN (`last_cmd.ts`): a terminal this page placed just now
// starts its program; any other with no live job waits STOPPED for the human's ▶.

/** The parts the terminal draws (`data-part`, #921). */
export const PARTS = ["terminal", "terminal-input", "terminal-stopped", "terminal-start"] as const;

const ACK_SIZE = 5000; // CHAR_COUNT_ACK_SIZE — VSCode's AckDataBufferer
/** What an off-screen terminal holds before backpressure takes over (chars). */
const HOLD_MAX = 2_000_000;
// how long a re-attach waits for the program to answer the one-row shrink
const REPAINT_WAIT_MS = 300;
// and at least this long, answered or not (a ConPTY redraws at once on any resize)
const REPAINT_MIN_MS = 150;

/** What the terminal service needs from the canvas page. */
export interface TerminalEnv {
  /** the canvas's `terminal_renderer` now (`auto` | `webgl` | `dom`) */
  choice(): unknown;
  /** called when the canvas's `terminal_renderer` changes */
  onChoice(fn: () => void): () => void;
  /** whether this page placed agent `id` just now (its first start is then due), and the program it was placed with */
  placed(id: string): Promise<{ start: boolean; argv: string[] }>;
  /** called each time the page's socket comes back after a drop */
  onReconnect(fn: () => void): () => void;
  /** the shown program's job ended (its `exit`): the canvas closes the cell, the agent lives on */
  ended?(id: string): void;
}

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
  .term-auto { position: absolute; bottom: 6px; right: 14px; z-index: 3; cursor: pointer; padding: 1px 6px; border-radius: ${tok("radius.control")};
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

interface XTermGlobals {
  Terminal: new (opts: unknown) => XTerm;
  FitAddon: { FitAddon: new () => unknown };
}
interface XTerm {
  cols: number;
  rows: number;
  loadAddon(a: unknown): void;
  open(el: HTMLElement): void;
  onData(cb: (data: string) => void): void;
  onResize(cb: (size: { cols: number; rows: number }) => void): void;
  write(data: string, cb?: () => void): void;
  reset(): void;
  refresh(start: number, end: number): void;
  scrollToBottom(): void;
  dispose(): void;
  options: { theme?: unknown; fontFamily?: string };
}

interface Job {
  job_id?: number;
  pty?: boolean;
  status?: string;
}

/** The page's xterm css (bundle.ts puts it in <head>), for a shadow root. */
const xtermCss = (): string => (typeof document === "undefined" ? "" : (document.querySelector('style[data-fantastic-vendor="xterm"]')?.textContent ?? ""));

/** Mount the page's terminal for exec agent `ctx.id` into `ctx.body`; the unmount. */
export function mountTerminal(ctx: RendererCtx, env: TerminalEnv): Unmount {
  let off: Unmount | null = null;
  let gone = false;
  void startTerminal(ctx, env).then(
    (u) => {
      if (gone) u();
      else off = u;
    },
    (e: Error) => {
      console.error(`[terminal] ${ctx.id}: ${e.message}`);
      ctx.body.textContent = `terminal: ${e.message}`;
    },
  );
  return () => {
    gone = true;
    off?.();
  };
}

async function startTerminal(ctx: RendererCtx, env: TerminalEnv): Promise<Unmount> {
  const frameBody = ctx.root.host as HTMLElement;
  const style = document.createElement("style");
  style.textContent = xtermCss() + TERM_CSS;
  ctx.root.prepend(style);
  const mount = document.createElement("div");
  mount.className = "term-host";
  ctx.body.appendChild(mount);
  const call = (p: Record<string, unknown>): Promise<unknown> => ctx.agent.call(p);

  // the vendored UMD bundles set globalThis.Terminal / globalThis.FitAddon.FitAddon
  await import("@xterm/xterm");
  await import("@xterm/addon-fit");
  const g = globalThis as unknown as Partial<XTermGlobals>;
  const TerminalCtor = g.Terminal;
  const FitAddonCtor = g.FitAddon?.FitAddon;
  if (typeof TerminalCtor !== "function") throw new Error("the vendored xterm set no globalThis.Terminal");
  if (typeof FitAddonCtor !== "function") throw new Error("the vendored addon-fit set no globalThis.FitAddon.FitAddon");
  const placed = await env.placed(ctx.id);
  const argv = placed.argv;
  const look = termLook(skinNow().skin);
  const term = new TerminalCtor({
    cursorBlink: true,
    fontSize: 13,
    fontFamily: look.fontFamily,
    allowTransparency: true,
    reflowOnResize: false, // freeze old lines; new output wraps at current width
    theme: look.theme,
  });
  const fit = new FitAddonCtor() as { fit(): void };
  term.loadAddon(fit);
  term.open(mount);
  // the padding goes on the TERMINAL element: the fit addon subtracts only its own
  // padding (xterm.js #1283)
  const xtEl = (term as unknown as { element?: HTMLElement }).element;
  if (xtEl) {
    xtEl.style.padding = "6px 14px 6px 8px";
    xtEl.style.boxSizing = "border-box";
    xtEl.style.height = "100%";
  }
  // the renderer the canvas chose (auto: DOM in WebKitGTK, else the shared WebGL);
  // a value that is not auto, webgl or dom is said loud, and no addon loads
  const useRenderer = async (): Promise<void> => {
    let mode: "webgl" | "dom";
    try {
      mode = resolveRenderer(env.choice() ?? "auto", { shell: readShell(), ua: navigator.userAgent }).in_use;
    } catch (err) {
      console.error(`[terminal] ${(err as Error).message}`);
      term.write(`\r\n[${(err as Error).message}]\r\n`);
      return;
    }
    await setRenderer(term, frameBody, mode);
  };
  await useRenderer();
  // the frame's terminal, for a probe that reads what it shows (E65/E66)
  (frameBody as unknown as { xterm?: XTerm }).xterm = term;
  // the parts a test addresses (#921): the terminal and the textarea xterm reads keys from
  mount.dataset["part"] = "terminal";
  (term as unknown as { textarea?: HTMLElement }).textarea?.setAttribute("data-part", "terminal-input");

  const fonts = (document as unknown as { fonts?: { ready: Promise<unknown> } }).fonts;
  if (fonts?.ready) {
    try {
      await fonts.ready;
    } catch {
      /* measure with what's resolved */
    }
  }

  let autoscroll = false;
  let scrollQueued = false;
  const scrollSoon = (): void => {
    if (!autoscroll || scrollQueued) return;
    scrollQueued = true;
    requestAnimationFrame(() => {
      scrollQueued = false;
      if (autoscroll) term.scrollToBottom();
    });
  };

  // THE JOB this frame draws (an integer); frames of any other job are not its own,
  // and frames before the job is known are held, then drawn
  let jobId: number | undefined;
  const early: Array<Record<string, unknown>> = [];
  let unsentAck = 0;
  const ackChars = (n: number): void => {
    if (jobId === undefined) return;
    unsentAck += n;
    while (unsentAck >= ACK_SIZE) {
      unsentAck -= ACK_SIZE;
      void call({ type: "ack", job_id: jobId, chars: ACK_SIZE });
    }
  };
  // OFF SCREEN, OUTPUT IS HELD (xterm.js #6208), acked up to HOLD_MAX, written in one go on screen
  let onScreen = true;
  let held: string[] = [];
  let heldChars = 0;
  const writeNow = (d: string): void => {
    term.write(d, () => {
      ackChars(d.length);
      scrollSoon();
    });
  };
  const draw = (e: Record<string, unknown>): void => {
    if (e["job_id"] !== jobId) return;
    const d = typeof e["data"] === "string" ? (e["data"] as string) : "";
    if (onScreen) return writeNow(d);
    held.push(d);
    heldChars += d.length;
    if (heldChars <= HOLD_MAX) ackChars(d.length);
  };
  const release = (): void => {
    if (held.length === 0) return;
    const all = held.join("");
    const acked = Math.min(heldChars, HOLD_MAX);
    held = [];
    heldChars = 0;
    term.write(all, () => {
      ackChars(all.length - acked);
      scrollSoon();
    });
  };
  const io = new IntersectionObserver((es) => {
    const vis = es.some((x) => x.isIntersecting);
    if (vis === onScreen) return;
    onScreen = vis;
    if (vis) release();
  });
  io.observe(frameBody);

  // THE LAST LAUNCHED COMMAND and the STOPPED overlay
  let last: TermState = { cmd: null, stopped: false };
  const bar = document.createElement("div");
  bar.className = "term-last";
  bar.innerHTML = `<span class="cmd"></span>`;
  ctx.body.appendChild(bar);
  const words = stoppedText(argv);
  const over = document.createElement("div");
  over.className = "term-stopped";
  over.dataset["part"] = "terminal-stopped";
  over.innerHTML = `<div class="box"><div class="title"></div><div class="note"></div><div class="row"><button class="start">▶ start</button><button class="again"></button></div></div>`;
  (over.querySelector(".title") as HTMLElement).textContent = words.title;
  (over.querySelector(".note") as HTMLElement).textContent = words.note;
  (over.querySelector(".start") as HTMLElement).dataset["part"] = "terminal-start";
  ctx.body.appendChild(over);
  // autoscroll, a chip on the terminal itself (the frame's head stays the canvas's)
  const auto = document.createElement("span");
  auto.className = "term-auto";
  auto.textContent = "↧";
  auto.title = "autoscroll to bottom on output";
  auto.addEventListener("click", (e) => {
    e.stopPropagation();
    autoscroll = !autoscroll;
    auto.classList.toggle("active", autoscroll);
    scrollSoon();
  });
  ctx.body.appendChild(auto);
  const drawLast = (): void => {
    bar.hidden = last.cmd === null;
    const c = bar.querySelector(".cmd") as HTMLElement;
    c.textContent = last.cmd === null ? "" : shortCmd(last.cmd);
    c.title = last.cmd ?? "";
    over.hidden = !last.stopped;
    const again = over.querySelector(".again") as HTMLButtonElement;
    again.hidden = argv.length > 0 || last.cmd === null;
    again.textContent = last.cmd === null ? "" : `▶ run ${shortCmd(last.cmd, 40)}`;
    again.title = last.cmd ?? "";
  };
  drawLast();

  // a job's end: the program stopped and the cell closes (its exec agent lives on; shown
  // again, it is STOPPED — ▶ starts it)
  let done = false;
  const ended = (e: Record<string, unknown>): void => {
    if (e["job_id"] !== jobId || done) return;
    done = true;
    jobId = undefined;
    last = { cmd: last.cmd, stopped: true };
    drawLast();
    env.ended?.(ctx.id);
  };

  let attaching = false;
  let answered: (() => void) | undefined;
  const offEvents = ctx.agent.on((e) => {
    const t = e["type"];
    if (t === "output") {
      // the PTY's bytes only: a call's own `output` event (a replay) carries no `data`
      if (typeof e["data"] !== "string") return;
      if (jobId !== undefined && !attaching) return draw(e);
      early.push(e);
      if (e["job_id"] === jobId) answered?.();
    } else if (t === "job_done") {
      if (jobId === undefined || attaching) early.push(e);
      else ended(e);
    } else if (t === "last_cmd" && typeof e["cmd"] === "string") {
      last = launched(last, e["cmd"]);
      drawLast();
    }
  });

  // THE INPUT BOX holds nothing typed (a text service could hand the line back)
  const box = (term as unknown as { textarea?: HTMLTextAreaElement }).textarea;
  let composing = false;
  if (box) {
    box.setAttribute("writingsuggestions", "false");
    box.setAttribute("autocomplete", "off");
    box.addEventListener("compositionstart", () => (composing = true));
    box.addEventListener("compositionend", () => (composing = false));
  }
  // KEYS IN ORDER: one write at a time; what is typed meanwhile goes next, whole
  let unsent = "";
  let writing = false;
  const sendKeys = async (): Promise<void> => {
    writing = true;
    while (unsent !== "" && jobId !== undefined) {
      const data = unsent;
      unsent = "";
      await call({ type: "write", job_id: jobId, data });
    }
    unsent = "";
    writing = false;
  };
  term.onData((data: string) => {
    if (jobId !== undefined) {
      unsent += data;
      if (!writing) void sendKeys();
    }
    if (box) setTimeout(() => !composing && (box.value = ""), 0);
  });
  term.onResize(({ cols, rows }) => {
    if (jobId !== undefined) void call({ type: "resize", job_id: jobId, cols, rows });
  });

  // an image paste → its bytes to the exec agent (a binary frame); text paste is xterm's
  const onPaste = async (ev: ClipboardEvent): Promise<void> => {
    for (const it of ev.clipboardData?.items ?? []) {
      if (it.kind !== "file" || !it.type.startsWith("image/")) continue;
      ev.preventDefault();
      const file = it.getAsFile();
      if (!file || jobId === undefined) return;
      const r = (await call({ type: "paste_image", job_id: jobId, data: new Uint8Array(await file.arrayBuffer()), mime: it.type })) as Record<string, unknown> | null;
      if (typeof r?.["error"] === "string") term.write(`\r\n[image paste failed: ${r["error"]}]\r\n`);
      return;
    }
  };
  const pasteEar = (ev: Event): void => void onPaste(ev as ClipboardEvent);
  mount.addEventListener("paste", pasteEar);

  const tightFit = (): void => {
    try {
      fit.fit();
      term.refresh(0, term.rows - 1);
      if (autoscroll) term.scrollToBottom();
    } catch {
      /* layout still settling */
    }
  };
  let roTimer: ReturnType<typeof setTimeout> | undefined;
  // a COALESCING debounce: the first callback after a quiet period arms a fixed timer
  const ro = new ResizeObserver(() => {
    if (roTimer) return;
    roTimer = setTimeout(() => {
      roTimer = undefined;
      requestAnimationFrame(tightFit);
    }, 80);
  });
  ro.observe(mount);
  // THE CANVAS'S RENDERER CHOICE CHANGES: switched live
  const offChoice = env.onChoice(() => {
    void useRenderer().then(() => {
      term.refresh(0, term.rows - 1);
      tightFit();
    });
  });
  tightFit();

  // START the program: the exec agent's `start` (acked with the job id, #839)
  const startJob = async (): Promise<Started> => {
    const r = (await call({
      type: "start",
      ...(argv.length ? { command: argv[0]!, args: argv.slice(1) } : {}),
      pty: { cols: term.cols, rows: term.rows },
    })) as { job_id?: number; error?: string } | null;
    const ran = r?.job_id;
    if (typeof ran !== "number") {
      term.write(`\r\n[${argv.length ? argv.join(" ") : "the login shell"} did not start: ${r?.error ?? JSON.stringify(r)}]\r\n`);
      return cutOff(r) ? "cut" : "refused";
    }
    jobId = ran;
    done = false;
    return "started";
  };
  const drainEarly = (covered: number): void => {
    runEarly(earlyPlan(early.splice(0), covered, jobId), draw, ended);
  };
  // ATTACH: the agent's live PTY job, resized and its ring replayed; none → its program
  // started when this page placed it just now, else STOPPED
  let firstStart = placed.start;
  const attach = async (again: boolean): Promise<void> => {
    if (again) {
      jobId = undefined;
      held = [];
      heldChars = 0;
      term.reset();
    }
    attaching = true;
    let covered = 0;
    const st = (await call({ type: "status" })) as { jobs?: Job[] } | null;
    const live = (st?.jobs ?? []).find((j) => j.pty === true && j.status === "running");
    const next = attachTo(last, typeof live?.job_id === "number", !firstStart);
    firstStart = false;
    last = next.state;
    if (typeof live?.job_id === "number") {
      jobId = live.job_id;
      done = false;
      await call({ type: "resize", job_id: jobId, cols: term.cols, rows: term.rows });
      const replay = (await call({ type: "output", job_id: jobId })) as { output?: string } | null;
      if (replay && typeof replay.output === "string") {
        covered = coveredBy(early, replay.output, jobId);
        term.write(replay.output);
      }
      // THE PROGRAM REDRAWS: one row off and back, the size restored after its answer
      await call({ type: "resize", job_id: jobId, cols: term.cols, rows: Math.max(1, term.rows - 1) });
      await Promise.all([
        new Promise<void>((res) => {
          answered = res;
          setTimeout(res, REPAINT_WAIT_MS);
        }),
        new Promise<void>((res) => setTimeout(res, REPAINT_MIN_MS)),
      ]);
      answered = undefined;
      await call({ type: "resize", job_id: jobId, cols: term.cols, rows: term.rows });
    } else if (next.start) {
      await startJob();
    }
    attaching = false;
    drainEarly(covered);
    drawLast();
  };
  const start = async (run: boolean): Promise<Started> => {
    term.reset();
    const r = await startJob();
    drainEarly(0);
    if (r !== "started") return r;
    if (run && last.cmd !== null && jobId !== undefined) void call({ type: "write", job_id: jobId, data: runLine(last.cmd) });
    last = pressed(last);
    drawLast();
    return r;
  };
  // ▶ and the re-attach take turns; a ▶ the dropping socket cut off goes again (`turns.ts`, #1108)
  const turn = turns({ attach, start, running: () => jobId !== undefined });
  (over.querySelector(".start") as HTMLElement).addEventListener("click", (e) => {
    e.stopPropagation();
    void turn.press(false);
  });
  (over.querySelector(".again") as HTMLElement).addEventListener("click", (e) => {
    e.stopPropagation();
    void turn.press(true);
  });
  await turn.attach(false);
  // the socket came back (the host restarted, perhaps): attach again
  const offBack = env.onReconnect(() => void turn.attach(true));

  return () => {
    offChoice();
    offBack();
    io.disconnect();
    offEvents();
    clearTimeout(roTimer);
    ro.disconnect();
    mount.removeEventListener("paste", pasteEar);
    delete (frameBody as unknown as { xterm?: XTerm }).xterm;
    term.dispose();
    style.remove();
    bar.remove();
    over.remove();
    auto.remove();
    mount.remove();
  };
}
