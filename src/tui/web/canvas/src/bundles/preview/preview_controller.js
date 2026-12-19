import { isRefusal, readAll, said } from "../files/file_bridge.js";
import { inRoot, nameOf, norm, parentOf, wire } from "../files/paths.js";
import { PAGE_LINES, modeFor, refine, targetOf } from "./preview_model.js";

// THE PREVIEWER'S CONTROLLER — what the preview cell does that is not drawing:
// what it is bound to and the file it loads and holds live. READ ONLY: the canvas
// holds `list`, `read`, `watch_path`, `unwatch_path` and `watch` on the project's
// files, so nothing here writes. No DOM; the previewer draws from it.

export class PreviewController {
  o;
  binding = { follow: true };
  fileMode = "file";
  /** the file or folder shown (null: an agent with no folder, or nothing) */
  path = null;
  agent = null;
  mode = "text";
  size = 0;
  content = { k: "none" };
  /** the text shown, and the version `read` answered it at */
  text = "";
  version = "";
  /** the file was removed on disk (it is held, so it shows again if it comes back) */
  gone = false;
  /** a one-line note for the person: a watch refused, … */
  notice = null;
  /** markdown shown as its source */
  source = false;
  /** the folder of this path is an agent (the ⇄ chip applies) */
  isAgent = false;
  held = null;
  seq = 0;
  /** counts the pages asked for: only the latest one's reply is applied */
  pageAsk = 0;
  /** counts the text reads of a followed file: only the latest one is applied */
  reads = 0;
  listener = null;
  disposed = false;
  /** the last bridge refusal of a read, for the verbs to pass on */
  lastRefusal = null;

  constructor(o) {
    this.o = o;
  }

  onChange(fn) {
    this.listener = fn;
  }

  changed() {
    if (!this.disposed) this.listener?.();
  }

  restore(meta) {
    if (typeof meta.pinned === "string" && inRoot(meta.pinned)) this.binding = { pinned: norm(meta.pinned) };
    else if (meta.follow === false && typeof meta.path === "string" && inRoot(meta.path)) this.binding = { pinned: norm(meta.path) };
    if (meta.mode === "agent") this.fileMode = "agent";
  }

  persist() {
    this.o.persist({ follow: "follow" in this.binding, pinned: "pinned" in this.binding ? this.binding.pinned : null, mode: this.fileMode, path: this.path });
  }

  /** The `title` line: the path and the mode. */
  title() {
    if (this.content.k === "agent") return `${this.agent ?? ""} · agent`;
    if (this.path === null) return "nothing selected";
    return `${this.path === "" ? "project" : this.path} · ${this.mode}`;
  }

  /** The shown path is held on the bridge: changes on disk reach this preview. */
  isLive() {
    return this.held !== null;
  }

  // ─── what to show ─────────────────────────────────────────────────────

  target() {
    const sel = this.o.selection();
    const base = targetOf(this.binding, sel?.path ?? null);
    if (base === null) {
      const only = "pinned" in this.binding ? null : (sel?.agent ?? null);
      return only !== null ? { path: null, agent: only, agentMode: true, isAgent: true } : { path: null, agent: null, agentMode: false, isAgent: false };
    }
    return { path: base, agent: null, agentMode: false, isAgent: false };
  }

  /** Bind to what the binding says now, and load it. */
  async refresh() {
    const my = ++this.seq;
    const t = this.target();
    this.notice = null;
    this.isAgent = t.isAgent;
    if (t.agentMode && t.agent !== null) {
      this.releaseHold();
      this.path = t.path;
      this.agent = t.agent;
      this.gone = false;
      this.content = { k: "agent", agent: t.agent };
      this.persist();
      this.changed();
      return;
    }
    this.agent = t.agent;
    if (t.path === null) {
      this.releaseHold();
      this.path = null;
      this.gone = false;
      this.content = { k: "none" };
      this.persist();
      this.changed();
      return;
    }
    if (t.path !== this.path) {
      this.source = false;
      this.gone = false;
    }
    this.path = t.path;
    this.persist();
    await this.load(my);
  }

  /** The entry for `path` from its folder's listing. */
  async stat(path) {
    if (path === "") return { entry: { name: "", path: "", type: "dir" } };
    const r = (await this.o.bridge.call({ type: "list", path: wire(parentOf(path)) }));
    // a file view reaches only its own path (`unauthorized` on the folder above it): its entry
    // is what its one `read` line proves (no size), and its name the last part of the path
    if (isRefusal(r) && r["reason"] === "unauthorized") {
      const head = (await this.o.bridge.call({ type: "read", path: wire(path), offset: 0, limit: 1 }));
      if (isRefusal(head)) return { refusal: head };
      return { entry: { name: path.split("/").pop() ?? path, path, type: "file" } };
    }
    if (isRefusal(r)) return { refusal: r };
    const files = Array.isArray(r["files"]) ? (r["files"]) : [];
    const f = files.find((x) => norm(String(x["path"])) === path);
    if (f === undefined) return { refusal: { error: `'${path}' is not in the project`, reason: "not_found" } };
    return {
      entry: { name: String(f["name"]), path, type: f["type"] === "dir" ? "dir" : "file", ...(typeof f["size"] === "number" ? { size: f["size"] } : {}) },
    };
  }

  async load(my) {
    const path = this.path;
    const st = await this.stat(path);
    if (my !== this.seq) return;
    if ("refusal" in st) {
      this.lastRefusal = st.refusal;
      this.mode = "error";
      this.content = { k: "error", error: said(st.refusal) };
      this.gone = st.refusal["reason"] === "not_found";
      await this.holdOn(path, my); // a file that is not there yet shows when it appears
      this.changed();
      return;
    }
    const e = st.entry;
    this.size = e.size ?? 0;
    this.mode = modeFor({ type: e.type, name: e.name, ...(e.size !== undefined ? { size: e.size } : {}) });
    this.gone = false;
    await this.holdOn(path, my);
    if (my !== this.seq) return;
    await this.content_(path, my);
    if (my !== this.seq) return;
    this.changed();
  }

  /** Follow `path` live; a refusal is said, not hidden. */
  async holdOn(path, my) {
    // a look still in flight when the cell is disposed takes no hold: nothing would ever let it go
    if (this.disposed) return;
    if (this.held !== path) {
      this.releaseHold();
      this.held = path;
      try {
        await this.o.hub.hold(path === "" ? "." : path, this.o.selfId, (c) => this.onEvent(c));
      } catch (err) {
        if (my === this.seq) this.notice = `not live: ${err.message}`;
        this.held = null;
      }
    }
  }

  releaseHold() {
    if (this.held !== null) this.o.hub.drop(this.held, this.o.selfId);
    this.held = null;
  }

  async content_(path, my) {
    const mode = this.mode;
    switch (mode) {
      case "dir": {
        const r = (await this.o.bridge.call({ type: "list", path: wire(path) }));
        if (my !== this.seq) return;
        if (isRefusal(r)) {
          this.mode = "error";
          this.content = { k: "error", error: said(r) };
          return;
        }
        const files = Array.isArray(r["files"]) ? (r["files"]) : [];
        this.content = {
          k: "dir",
          entries: files.map((f) => ({ name: String(f["name"]), path: norm(String(f["path"])), type: f["type"] === "dir" ? "dir" : "file", ...(typeof f["size"] === "number" ? { size: f["size"] } : {}) })),
        };
        return;
      }
      case "text":
      case "markdown": {
        const r = await readAll(this.o.bridge, path);
        if (my !== this.seq) return;
        if (!r.ok) {
          const refined = refine(mode, r.refusal);
          this.mode = refined.mode;
          this.content = refined.mode === "binary" ? { k: "binary", size: this.size } : { k: "error", error: said(r.refusal) };
          return;
        }
        this.text = r.text;
        this.version = r.version;
        this.content = { k: "text" };
        return;
      }
      case "large":
        await this.page(0, my);
        return;
      case "binary":
        this.content = { k: "binary", size: this.size };
        return;
      case "error":
        return;
    }
  }

  /** One page of a large file: `PAGE_LINES` lines of `read` from line `n * PAGE_LINES`
   *  (`read` has no size cap; its `total` says how many lines the file holds). */
  async page(n, my = this.seq) {
    if (this.path === null) return;
    const at = Math.max(0, n);
    // the latest page asked for decides: a reply that comes back after a newer page was asked for is dropped
    const mine = ++this.pageAsk;
    const r = (await this.o.bridge.call({ type: "read", path: wire(this.path), offset: at * PAGE_LINES, limit: PAGE_LINES }));
    if (my !== this.seq || mine !== this.pageAsk) return;
    if (isRefusal(r)) {
      const refined = refine("text", r);
      if (refined.mode === "binary") {
        this.mode = "binary";
        this.content = { k: "binary", size: this.size };
      } else this.content = { k: "error", error: said(r) };
    } else {
      const lines = Array.isArray(r["lines"]) ? (r["lines"]) : [];
      this.content = { k: "large", page: at, total: Number(r["total"] ?? 0), text: lines.map((l) => String(l.text ?? "")).join("\n") };
    }
    this.changed();
  }

  /** The bridge reported `c` under a path this preview holds. */
  onEvent(c) {
    if (this.disposed || this.path === null) return;
    if (this.mode === "dir" && (c.path === this.path || parentOf(c.path) === this.path)) {
      void this.refresh();
      return;
    }
    if (c.path !== this.path) return;
    if (c.kind === "deleted") {
      this.gone = true;
      this.content = { k: "deleted" };
      this.changed();
      return;
    }
    this.gone = false;
    void this.refresh();
  }

  // ─── what the cell does ───────────────────────────────────────────────

  setSource(on) {
    this.source = on;
    this.changed();
  }

  async pin(path) {
    this.binding = { pinned: norm(path) };
    await this.refresh();
  }

  async unpin() {
    this.binding = { follow: true };
    await this.refresh();
  }

  /** Switch an agent folder between its files and the live agent. */
  async setFileMode(m) {
    this.fileMode = m;
    await this.refresh();
  }

  dispose() {
    this.disposed = true;
    this.releaseHold();
    this.o.hub.dropAll(this.o.selfId);
    this.listener = null;
  }

  /** The name of the file shown. */
  name() {
    return this.path === null ? "" : nameOf(this.path);
  }
}
