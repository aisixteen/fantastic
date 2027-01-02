import { ViewModel, batch, computed, signal, untracked } from "../../client/vm.js";
import { isRefusal, readAll, readBytes, said } from "../files/file_bridge.js";
import { inRoot, nameOf, norm, parentOf, wire } from "../files/paths.js";
import { navOf } from "../files/files_vm.js";
import { crumbs, kindOf, metaOf, noViewHandler } from "./header_model.js";
import { parseMarkdown, dirOf } from "../markdown/markdown.js";
import { HIGHLIGHT_MAX, IMAGE_MAX, PAGE_LINES, PDF_MAX, extOf, human, mimeOf, modeFor, placeOfLine, refine, rowsOf, targetOf, zoomed } from "./preview_model.js";

// THE PREVIEWER'S VIEW-MODEL (#1100): what the preview cell is bound to and the file it loads and
// holds live. READ ONLY: the canvas holds `list`, `read`, `read_stream`, `watch_path`, `unwatch_path` and
// `watch` on the project's files, so nothing here writes. No DOM; the previewer draws from it. It is the ONE
// shared preview: the file renderer and the tree's selection both reach it through `ctx.page.preview`.
//
//   inputs     binding (follow the tree, or pinned to a path), fileMode (file or agent), source
//              (markdown as its source), local (a note the person's own action left), version (the
//              loaded thing changed: path, agent, mode, content, text), files.selection
//   outputs    header, note, body, at (the row to scroll to)
//   commands   refresh, pin, unpin, setFileMode, toggleMode, togglePin, setSource, zoomBy, page, say, back, openAmong
//   services   bridge + hub (the file agent's list/read/read_stream/watch), selfId, persist, files (the page's FilesVM)

const dirRows = (entries) =>
  [...entries]
    .sort((a, b) => (a.type === b.type ? a.name.localeCompare(b.name) : a.type === "dir" ? -1 : 1))
    .map((e) => ({ name: `${e.type === "dir" ? "📁" : "⋯"} ${e.name}`, size: e.type === "dir" ? "" : human(e.size ?? -1) }));

export class PreviewVM extends ViewModel {
  o;
  files;
  binding = signal({ follow: true });
  fileMode = signal("file");
  source = signal(false);
  local = signal(null);
  version = signal(0);
  /** the row of the text shown to scroll to ({row, rows}, from 0): the line the opened file was asked at (#1374). A new
   *  object each time a line is asked for; null: none was. */
  at = signal(null);
  // the open whose line `at` says: each open is shown once, and a change on disk moves nothing
  #went = null;
  /** the file or folder shown (null: an agent with no folder, or nothing) */
  path = null;
  agent = null;
  mode = "text";
  size = 0;
  content = { k: "none" };
  /** the text shown, and the version `read` answered it at */
  text = "";
  textVersion = "";
  /** how far a pinch took the picture or the PDF shown (1: the size it opens at); kept when the file changes on disk */
  zoom = 1;
  /** the file was removed on disk (it is held, so it shows again if it comes back) */
  gone = false;
  /** a one-line note for the person: a watch refused, ... */
  notice = null;
  /** the folder of this path is an agent (the mode chip applies) */
  isAgent = false;
  held = null;
  seq = 0;
  /** the changes of the shown path heard so far, and the `seq` of the look that is running (0: none) */
  heard = 0;
  looking = 0;
  /** counts the pictures and PDFs read: each read is drawn */
  bytesRead = 0;
  /** counts the pages asked for: only the latest one's reply is applied */
  pageAsk = 0;
  /** the last bridge refusal of a read, for the verbs to pass on */
  lastRefusal = null;

  /** the bar: path, kind, meta and which chips apply */
  header = computed(() => {
    this.version.value;
    const binding = this.binding.value;
    const agentView = this.content.k === "agent";
    const parts = agentView ? [this.agent ?? ""] : crumbs(this.path);
    const kind = kindOf(this.mode, agentView);
    const agentOnly = this.path === null && this.agent !== null;
    return {
      hidden: parts.length === 0,
      title: parts.length === 0 ? "nothing selected" : parts.join(" / "),
      hint: this.path ?? "",
      live: this.isLive() && !this.gone,
      kind,
      glyph: kind === "folder" ? "📁" : kind === "agent" ? "◇" : "▤",
      name: agentView ? (this.agent ?? "") : this.path === "" ? "project" : this.name(),
      meta: agentView ? "" : metaOf({ name: this.name(), ...(this.size > 0 ? { size: this.size } : {}), ...(this.content.k === "text" ? { text: this.text } : {}) }),
      modeChip: this.isAgent && !agentOnly ? { text: agentView ? "⇄ agent" : "⇄ file", title: agentView ? "show the agent's files" : "show the live agent" } : null,
      pinned: "pinned" in binding,
      sourceChip: this.mode === "markdown" && this.content.k === "text" ? { active: this.source.value } : null,
      // THE OPENED FILE (#1374): Back, and the previous and the next file of its card; only in the preview pinned to it
      nav: navOf(this.files.opened.value, "pinned" in binding ? this.path : null),
    };
  });

  /** what decides whether the body is drawn again: the shown thing */
  bodyKey = computed(() => {
    this.version.value;
    const c = this.content;
    const sub =
      c.k === "text"
        ? `${this.textVersion}:${this.source.value}`
        : c.k === "large"
          ? `${c.page}:${c.total}`
          : c.k === "dir"
            ? c.entries.map((e) => e.name + e.size).join("|")
            : c.k === "agent"
              ? c.agent
              : c.k === "error"
                ? c.error
                : c.k === "image" || c.k === "pdf"
                  ? c.n
                  : "";
    return `${this.path}:${this.mode}:${c.k}:${sub}`;
  });

  /** the body's model: one of message, card, dir, markdown, text, image, pdf, large, agent (made again only when the shown thing changed) */
  body = computed(() => {
    this.bodyKey.value;
    return untracked(() => this.bodyOf());
  });

  /** the note line: the watch's notice, else what the person's own action said, else the body's */
  note = computed(() => {
    this.version.value;
    return this.notice ?? this.local.value ?? this.body.value.warn ?? null;
  });

  constructor(o) {
    super();
    this.o = o;
    this.files = o.files;
    this.restore(o.state ?? {});
    // a new selection of the tree shows when this preview follows it; the first run is the first look
    let first = true;
    this.effect(() => {
      this.files.selection.value;
      untracked(() => {
        if (first || "follow" in this.binding.value) void this.refresh();
        first = false;
      });
    });
    // a file opened at a line shows it, once its text is here
    this.effect(() => {
      this.version.value;
      const op = this.files.opened.value;
      untracked(() => void this.toLine(op));
    });
    // a body drawn again leaves no stale local note behind
    this.effect(() => {
      this.body.value;
      untracked(() => {
        this.local.value = null;
      });
    });
  }

  changed() {
    if (!this.disposed) this.version.value++;
  }

  /** Back from the opened file, and to another file of its card (the page's, `files_vm.js`). */
  back() {
    this.files.back();
  }

  openAmong(path) {
    this.files.openAmong(path);
  }

  restore(meta) {
    if (typeof meta.pinned === "string" && inRoot(meta.pinned)) this.binding.value = { pinned: norm(meta.pinned) };
    else if (meta.follow === false && typeof meta.path === "string" && inRoot(meta.path)) this.binding.value = { pinned: norm(meta.path) };
    if (meta.mode === "agent") this.fileMode.value = "agent";
  }

  persist() {
    const b = this.binding.value;
    this.o.persist({ follow: "follow" in b, pinned: "pinned" in b ? b.pinned : null, mode: this.fileMode.value, path: this.path });
  }

  /** The shown path is held on the bridge: changes on disk reach this preview. */
  isLive() {
    return this.held !== null;
  }

  /** The name of the file shown. */
  name() {
    return this.path === null ? "" : nameOf(this.path);
  }

  // ─── what to show ─────────────────────────────────────────────────────

  target() {
    const sel = this.files.selection.value;
    const b = this.binding.value;
    const base = targetOf(b, sel?.path ?? null);
    if (base === null) {
      const only = "pinned" in b ? null : (sel?.agent ?? null);
      return only !== null ? { path: null, agent: only, agentMode: true, isAgent: true } : { path: null, agent: null, agentMode: false, isAgent: false };
    }
    return { path: base, agent: null, agentMode: false, isAgent: false };
  }

  /** Bind to what the binding says now, and load it. */
  async refresh() {
    const my = ++this.seq;
    const t = untracked(() => this.target());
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
      this.source.value = false;
      this.zoom = 1;
      this.gone = false;
    }
    this.path = t.path;
    this.persist();
    // ONE LOOK AT A TIME (#1521): what changed while it ran is looked at once more after it
    this.looking = my;
    // after two looks whose reads were given up one reads to its end: a file that never rests is shown too
    let given = 0;
    try {
      for (let heard = -1; heard !== this.heard && my === this.seq && !this.disposed; ) {
        heard = this.heard;
        given = (await this.load(my, given >= 2)) === false ? given + 1 : 0;
      }
    } finally {
      if (this.looking === my) this.looking = 0;
    }
  }

  /** The shown path changed on disk: it is looked at again, after the look that is running when there is one. */
  again() {
    this.heard++;
    if (this.looking !== this.seq) void this.refresh();
  }

  /** The entry for `path` from its folder's listing. */
  async stat(path) {
    if (path === "") return { entry: { name: "", path: "", type: "dir" } };
    const r = (await this.o.bridge.call({ type: "list", path: wire(parentOf(path)) }));
    // a file view reaches only its own path: the folder above it is outside (`unauthorized`), or the view
    // holds no `list` on its bridge at all (`not_allowed`, #1508). Its entry is what its one `read` line proves
    // (no size), and its name the last part of the path
    if (isRefusal(r) && (r["reason"] === "unauthorized" || r["reason"] === "not_allowed")) {
      const head = (await this.o.bridge.call({ type: "read", path: wire(path), offset: 0, limit: 1 }));
      // `read` refuses a file that is not text by its `path`: the file is there
      if (isRefusal(head) && refine("text", head).mode !== "binary") return { refusal: head };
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

  /** One look at `path`; false: its read was given up for a change. `whole`: no change stops it. */
  async load(my, whole) {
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
    // a read in several pieces stops between them once the file changed: a look follows, and it stays as it was shown
    const heard = this.heard;
    const still = () => my === this.seq && (whole || heard === this.heard) && !this.disposed;
    const overtaken = (await this.content_(path, my, still)) === false;
    if (my !== this.seq) return;
    if (overtaken) return false;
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

  /** Reads what `path` shows; false: the read was given up (`still`), and nothing of it is taken. */
  async content_(path, my, still) {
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
        const r = await readAll(this.o.bridge, path, { still, ...(this.size > 0 ? { size: this.size } : {}) });
        if (my !== this.seq) return;
        if (!r.ok && r.refusal["reason"] === "overtaken") return false;
        if (!r.ok) {
          const refined = refine(mode, r.refusal);
          this.mode = refined.mode;
          this.content = refined.mode === "binary" ? { k: "binary", size: this.size } : { k: "error", error: said(r.refusal) };
          return;
        }
        this.text = r.text;
        this.textVersion = r.version;
        this.content = { k: "text" };
        return;
      }
      case "image":
      case "pdf": {
        const r = await readBytes(this.o.bridge, path, mode === "pdf" ? PDF_MAX : IMAGE_MAX, { still });
        if (my !== this.seq) return;
        if (!r.ok && r.refusal["reason"] === "overtaken") return false;
        if (r.ok) {
          this.size = r.bytes.length;
          this.content = { k: mode, bytes: r.bytes, n: ++this.bytesRead };
        } else if (r.refusal["reason"] === "too_large") {
          this.mode = "binary";
          this.size = r.refusal["size"];
          this.content = { k: "binary", size: this.size };
        } else {
          this.mode = "error";
          this.content = { k: "error", error: said(r.refusal) };
        }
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

  /** THE LINE THE OPENED FILE WAS ASKED AT (#1374), when this preview is pinned to that file and its text is loaded: `at`
   *  says the row. A large file goes to the page that holds the line first; a Markdown file is shown as its source, since
   *  only that has lines. Past the end it is the last line; a file that is not text has none, so nothing is done. */
  async toLine(op) {
    if (op === null || op.line === undefined || op === this.#went) return;
    if (!("pinned" in this.binding.value) || op.path !== this.path) return;
    const c = this.content;
    if (c.k === "text") {
      this.#went = op;
      const rows = rowsOf(this.text);
      batch(() => {
        if (this.mode === "markdown") this.source.value = true;
        this.at.value = { row: placeOfLine(op.line, rows).row, rows };
      });
    } else if (c.k === "large") {
      this.#went = op;
      const { page, row } = placeOfLine(op.line, c.total, PAGE_LINES);
      // read also when it is the page shown: the latest page asked for decides, so one still read for an earlier open is dropped
      await this.page(page);
      const now = this.content;
      if (!this.disposed && now.k === "large" && now.page === page) this.at.value = { row, rows: rowsOf(now.text) };
    }
  }

  /** The bridge reported `c` under a path this preview holds. */
  onEvent(c) {
    if (this.disposed || this.path === null) return;
    if (this.mode === "dir" && (c.path === this.path || parentOf(c.path) === this.path)) {
      this.again();
      return;
    }
    if (c.path !== this.path) return;
    if (c.kind === "deleted") {
      this.seq++; // a read still running is not what is shown any more: it stops
      this.gone = true;
      this.content = { k: "deleted" };
      this.changed();
      return;
    }
    this.gone = false;
    this.again();
  }

  // ─── what the cell does ───────────────────────────────────────────────

  setSource(on) {
    this.source.value = on;
  }

  /** A pinch over the picture or the PDF: `by` times what it is. The zoom it has now. */
  zoomBy(by) {
    this.zoom = zoomed(this.mode, this.zoom, by);
    return this.zoom;
  }

  /** A note of the person's own action (null: none); a new body clears it. */
  say(m) {
    this.local.value = m;
  }

  async pin(path) {
    this.binding.value = { pinned: norm(path) };
    await this.refresh();
  }

  async unpin() {
    this.binding.value = { follow: true };
    await this.refresh();
  }

  /** The Pin chip: pinned, it follows the tree again; else it pins what it shows. */
  togglePin() {
    if ("pinned" in this.binding.value) return this.unpin();
    if (this.path !== null) return this.pin(this.path);
    this.say("nothing to pin: select a file first");
  }

  /** Switch an agent folder between its files and the live agent. */
  async setFileMode(m) {
    this.fileMode.value = m;
    await this.refresh();
  }

  /** The mode chip. */
  async toggleMode() {
    await this.setFileMode(this.fileMode.value === "agent" ? "file" : "agent");
    this.say(null);
  }

  /** What an agent with no view of its own shows (its name card), or the error to say. */
  noView(id, message) {
    const handler = noViewHandler(message);
    if (handler === null) return { error: `agent ${id}: ${message}` };
    const info = this.files.roster?.byId.get(id);
    return { card: { name: info !== undefined && info.displayName !== "" ? info.displayName : id, tag: handler.replace(/\.tools$/, "") } };
  }

  /** True while the agent `id` is still what this preview shows. */
  showsAgent(id) {
    return this.content.k === "agent" && this.agent === id;
  }

  bodyOf() {
    const c = this.content;
    switch (c.k) {
      case "none":
        return { k: "message", cls: "pv-empty", text: untracked(() => this.target()).path === null ? "Select a file or an agent in the tree." : "Loading…" };
      case "error":
        return { k: "message", cls: "pv-error", text: c.error };
      case "deleted":
        return { k: "card", lines: [`${this.name()} was deleted on disk`, "it shows again if it comes back"] };
      case "dir": {
        const rows = dirRows(c.entries);
        return rows.length === 0 ? { k: "message", cls: "pv-empty", text: "This folder is empty." } : { k: "dir", rows };
      }
      case "text": {
        if (this.mode === "markdown" && !this.source.value) return { k: "markdown", ast: parseMarkdown(this.text), dir: dirOf(this.path ?? "") };
        const big = this.text.length > HIGHLIGHT_MAX;
        return { k: "text", text: this.text, name: this.name(), big, warn: big ? "a large file: shown without highlighting" : null };
      }
      case "image":
      case "pdf":
        return { k: c.k, name: this.name(), bytes: c.bytes, mime: mimeOf(this.name()) };
      case "binary":
        return { k: "card", lines: [this.name(), `${extOf(this.name()) || "no extension"} · ${human(c.size)}`, "binary: no content is shown"] };
      case "large": {
        const pages = Math.max(1, Math.ceil(c.total / PAGE_LINES));
        return {
          k: "large",
          text: c.text,
          label: `page ${c.page + 1}/${pages} · ${c.total} lines · ${human(this.size)} · read only`,
          prev: { title: `the previous ${PAGE_LINES} lines`, off: c.page === 0, to: c.page - 1 },
          next: { title: `the next ${PAGE_LINES} lines`, off: c.page + 1 >= pages, to: c.page + 1 },
        };
      }
      case "agent":
        return { k: "agent", agent: c.agent };
    }
  }

  dispose() {
    if (this.disposed) return;
    super.dispose();
    this.releaseHold();
    this.o.hub.dropAll(this.o.selfId);
  }
}
