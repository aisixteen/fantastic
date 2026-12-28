import { ViewModel, computed, signal } from "../../client/vm.js";
import { xtermColor } from "../skin/tokens.js";
import { attach as attachTo, launched, pressed, runLine, shortCmd, stoppedText } from "./last_cmd.js";
import { coveredBy, earlyPlan, runEarly } from "./early.js";
import { resolveRenderer } from "./renderer.js";
import { cutOff, turns } from "./turns.js";

// THE PAGE'S TERMINAL, AS A VIEW-MODEL (#1100). One per exec agent's cell; `terminal_view.js` is
// its view (xterm, the shared WebGL atlas, the overlay) and holds no state of its own.
//
//   inputs     choice (auto | webgl | dom: the canvas's `terminal_renderer`), job (the PTY job it
//              draws, a number, or undefined), last ({cmd, stopped}), size, onScreen, autoscroll
//   outputs    status (running | stopped | idle), look (the skin's xterm theme and font),
//              renderer (what draws it in this tab: {mode, why}, or {error}), bar, overlay
//   commands   start(run) (the ▶), reattach(again), input(data), resize(cols, rows),
//              pasteImage(mime, bytes), visible(on), toggleAuto(), open()
//   services   agent (call, on), id, env (the page's: skin, choice, onChoice, onReconnect, ended),
//              screen (what the view draws on: write(data, done), reset()), placed
//              ({start, argv}), where ({shell, ua}), clock
//
// Flow control (VSCode's ack), what an off-screen terminal holds, the frames held while an attach
// runs, the keys sent in order and the ▶/re-attach turns are the rules in this file and in
// `early.js`, `last_cmd.js` and `turns.js`.

const ACK_SIZE = 5000; // CHAR_COUNT_ACK_SIZE — VSCode's AckDataBufferer
/** What an off-screen terminal holds before backpressure takes over chars. */
const HOLD_MAX = 2_000_000;
// how long a re-attach waits for the program to answer the one-row shrink
const REPAINT_WAIT_MS = 300;
// and at least this long, answered or not (a ConPTY redraws at once on any resize)
const REPAINT_MIN_MS = 150;

/** A skin's xterm theme and font: `color.terminal.*` (#rrggbb, or #rrggbbaa
 *  below alpha 1 — the background stays `#00000000`) and `font.family.terminal`. */
export function termLook(skin) {
  const c = (p) => xtermColor(skin.values.get(p));
  return {
    theme: { background: c("color.terminal.bg"), foreground: c("color.terminal.fg"), cursor: c("color.terminal.cursor") },
    fontFamily: skin.css.get("font.family.terminal"),
  };
}

/** The renderer a choice means in this tab: {mode, why}, or {error} for a value that is not
 *  auto, webgl or dom (a hand-edited record). */
export function rendererOf(choice, where) {
  try {
    const r = resolveRenderer(choice, where);
    return { mode: r.in_use, why: r.why };
  } catch (err) {
    return { error: err.message };
  }
}

/** The bar of the last launched command, and the STOPPED overlay's buttons, for `last`
 *  ({cmd, stopped}) of a cell run with `argv`. */
export function lastShape(last, argv) {
  return {
    bar: { hidden: last.cmd === null, text: last.cmd === null ? "" : shortCmd(last.cmd), title: last.cmd ?? "" },
    overlay: {
      hidden: !last.stopped,
      againHidden: argv.length > 0 || last.cmd === null,
      againText: last.cmd === null ? "" : `▶ run ${shortCmd(last.cmd, 40)}`,
      againTitle: last.cmd ?? "",
    },
  };
}

export class TerminalVM extends ViewModel {
  choice = signal("auto");
  job = signal(undefined);
  last = signal({ cmd: null, stopped: false });
  size = signal({ cols: 80, rows: 24 });
  onScreen = signal(true);
  autoscroll = signal(false);
  status = computed(() => (this.job.value !== undefined ? "running" : this.last.value.stopped ? "stopped" : "idle"));
  look = computed(() => termLook(this.env.skin.skin.value));
  renderer = computed(() => rendererOf(this.choice.value, this.where));
  shape = computed(() => lastShape(this.last.value, this.argv));

  // the frames held while an attach runs, the unacked count, what an off-screen terminal holds,
  // the keys not yet sent
  #early = [];
  #unsentAck = 0;
  #held = [];
  #heldChars = 0;
  #unsent = "";
  #writing = false;
  #attaching = false;
  #done = false;
  #answered = undefined;
  #firstStart;
  #turn;

  constructor({ agent, id, env, screen, placed, where, size, clock = globalThis }) {
    super();
    this.agent = agent;
    this.id = id;
    this.env = env;
    this.screen = screen;
    this.where = where;
    this.clock = clock;
    this.argv = placed.argv;
    this.words = stoppedText(placed.argv);
    this.#firstStart = placed.start;
    if (size) this.size.value = size;
    this.choice.value = env.choice() ?? "auto";
    this.#turn = turns({
      attach: (again) => this.#attach(again),
      start: (run) => this.#start(run),
      running: () => this.job.peek() !== undefined,
    });
    // the canvas's renderer choice changes: switched live
    this.own(env.onChoice(() => (this.choice.value = env.choice() ?? "auto")));
    this.own(agent.on((e) => this.heard(e)));
  }

  /** Attach to the agent's live PTY job (else start its program, if this page placed it just now,
   *  else STOPPED), and attach again each time the socket comes back: followed from before the
   *  first attach, which a drop can cut (what the job prints then is in no event). */
  async open() {
    this.own(this.env.onReconnect(() => void this.reattach(true)));
    await this.reattach(false);
  }

  /** ▶: start the program (`run`: and type the last command into it). Takes its turn. */
  start(run) {
    return this.#turn.press(run);
  }

  /** Attach again (`again`: the screen is cleared and the job found anew). Takes its turn. */
  reattach(again) {
    return this.#turn.attach(again);
  }

  /** Typed bytes: sent in order, one write at a time; what is typed meanwhile goes next, whole. */
  input(data) {
    if (this.job.peek() === undefined) return;
    this.#unsent += data;
    if (!this.#writing) void this.#sendKeys();
  }

  /** The screen's size changed. */
  resize(cols, rows) {
    this.size.value = { cols, rows };
    const job = this.job.peek();
    if (job !== undefined) void this.agent.call({ type: "resize", job_id: job, cols, rows });
  }

  /** An image on the clipboard: its bytes to the exec agent. */
  async pasteImage(mime, bytes) {
    const job = this.job.peek();
    if (job === undefined) return;
    const r = await this.agent.call({ type: "paste_image", job_id: job, data: bytes, mime });
    if (typeof r?.["error"] === "string") this.screen.write(`\r\n[image paste failed: ${r["error"]}]\r\n`);
  }

  /** The cell is on screen or not: off screen, output is held (xterm.js #6208). */
  visible(on) {
    if (on === this.onScreen.peek()) return;
    this.onScreen.value = on;
    if (on) this.#release();
  }

  toggleAuto() {
    this.autoscroll.value = !this.autoscroll.peek();
  }

  /** An event of the exec agent. */
  heard(e) {
    const t = e["type"];
    if (t === "output") {
      // the PTY's bytes only: a call's own `output` event (a replay) carries no `data`
      if (typeof e["data"] !== "string") return;
      if (this.job.peek() !== undefined && !this.#attaching) return this.#draw(e);
      this.#early.push(e);
      if (e["job_id"] === this.job.peek()) this.#answered?.();
    } else if (t === "job_done") {
      if (this.job.peek() === undefined || this.#attaching) this.#early.push(e);
      else this.#ended(e);
    } else if (t === "last_cmd" && typeof e["cmd"] === "string") {
      this.last.value = launched(this.last.peek(), e["cmd"]);
    }
  }

  #ack(n) {
    const job = this.job.peek();
    if (job === undefined) return;
    this.#unsentAck += n;
    while (this.#unsentAck >= ACK_SIZE) {
      this.#unsentAck -= ACK_SIZE;
      void this.agent.call({ type: "ack", job_id: job, chars: ACK_SIZE });
    }
  }

  #draw(e) {
    if (e["job_id"] !== this.job.peek()) return;
    const d = typeof e["data"] === "string" ? e["data"] : "";
    if (this.onScreen.peek()) return this.screen.write(d, () => this.#ack(d.length));
    this.#held.push(d);
    this.#heldChars += d.length;
    if (this.#heldChars <= HOLD_MAX) this.#ack(d.length);
  }

  #release() {
    if (this.#held.length === 0) return;
    const all = this.#held.join("");
    const acked = Math.min(this.#heldChars, HOLD_MAX);
    this.#held = [];
    this.#heldChars = 0;
    this.screen.write(all, () => this.#ack(all.length - acked));
  }

  // a job's end: the program stopped and the cell closes (its exec agent lives on; shown
  // again, it is STOPPED — ▶ starts it)
  #ended(e) {
    if (e["job_id"] !== this.job.peek() || this.#done) return;
    this.#done = true;
    this.job.value = undefined;
    this.last.value = { cmd: this.last.peek().cmd, stopped: true };
    this.env.ended?.(this.id);
  }

  async #sendKeys() {
    this.#writing = true;
    while (this.#unsent !== "" && this.job.peek() !== undefined) {
      const data = this.#unsent;
      this.#unsent = "";
      await this.agent.call({ type: "write", job_id: this.job.peek(), data });
    }
    this.#unsent = "";
    this.#writing = false;
  }

  // the exec agent's `start` (acked with the job id, #839)
  async #startJob() {
    const { cols, rows } = this.size.peek();
    const r = await this.agent.call({
      type: "start",
      ...(this.argv.length ? { command: this.argv[0], args: this.argv.slice(1) } : {}),
      pty: { cols, rows },
    });
    const ran = r?.job_id;
    if (typeof ran !== "number") {
      this.screen.write(`\r\n[${this.argv.length ? this.argv.join(" ") : "the login shell"} did not start: ${r?.error ?? JSON.stringify(r)}]\r\n`);
      return cutOff(r) ? "cut" : "refused";
    }
    this.job.value = ran;
    this.#done = false;
    return "started";
  }

  #drainEarly(covered) {
    runEarly(
      earlyPlan(this.#early.splice(0), covered, this.job.peek()),
      (e) => this.#draw(e),
      (e) => this.#ended(e),
    );
  }

  #pause(ms) {
    return new Promise((res) => this.clock.setTimeout(res, ms));
  }

  async #attach(again) {
    const call = (p) => this.agent.call(p);
    if (again) {
      this.job.value = undefined;
      this.#held = [];
      this.#heldChars = 0;
      this.screen.reset();
    }
    this.#attaching = true;
    let covered = 0;
    const st = await call({ type: "status" });
    const live = (st?.jobs ?? []).find((j) => j.pty === true && j.status === "running");
    const next = attachTo(this.last.peek(), typeof live?.job_id === "number", !this.#firstStart);
    this.#firstStart = false;
    this.last.value = next.state;
    if (typeof live?.job_id === "number") {
      this.job.value = live.job_id;
      this.#done = false;
      const { cols, rows } = this.size.peek();
      await call({ type: "resize", job_id: live.job_id, cols, rows });
      const replay = await call({ type: "output", job_id: live.job_id });
      if (replay && typeof replay.output === "string") {
        covered = coveredBy(this.#early, replay.output, live.job_id);
        this.screen.write(replay.output);
      }
      // THE PROGRAM REDRAWS: one row off and back, the size restored after its answer
      await call({ type: "resize", job_id: live.job_id, cols, rows: Math.max(1, rows - 1) });
      await Promise.all([
        new Promise((res) => {
          this.#answered = res;
          this.clock.setTimeout(res, REPAINT_WAIT_MS);
        }),
        this.#pause(REPAINT_MIN_MS),
      ]);
      this.#answered = undefined;
      const now = this.size.peek();
      await call({ type: "resize", job_id: live.job_id, cols: now.cols, rows: now.rows });
    } else if (next.start) {
      await this.#startJob();
    }
    this.#attaching = false;
    this.#drainEarly(covered);
  }

  async #start(run) {
    this.screen.reset();
    const r = await this.#startJob();
    this.#drainEarly(0);
    if (r !== "started") return r;
    const last = this.last.peek();
    if (run && last.cmd !== null && this.job.peek() !== undefined) void this.agent.call({ type: "write", job_id: this.job.peek(), data: runLine(last.cmd) });
    this.last.value = pressed(last);
    return r;
  }
}
