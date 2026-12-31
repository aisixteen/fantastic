// A FILE BRIDGE'S renderer (`export function mount(ctx)`), for a record with no `view` (#1460): the folder it serves,
// the paths it allows, whether it only reads, and the entries of the folder. A file or folder VIEW of it is drawn by
// `file_renderer.js`.
//
// The facts are the bridge's reflect, whole (`detail: full`: its tree node names the allowed paths). The entries are
// its `list`, one per open folder; each folder shown is followed (`watch_path`), so what comes, goes or changes on
// disk shows. A folder opens in place and a file opens on the page, as in the agents list. A file opens only where
// the page's own files hold this bridge's folder (`ctx.page.stat`): elsewhere its row is no button.
import { ReadingVM, dictOf, el, empty, facts, head, mountView, pathText, pills, reader, refusalOf, refused, section, stringsOf } from "@fantastic/client/agent_view.js";
import { batch, computed, signal } from "@fantastic/client/vm.js";
import { sizeText } from "@fantastic/file_head.mjs";

export const PARTS = ["entry:", "entry-size", "more:"];

// pure

/** How many entries of a folder are drawn, and how many more a press adds. */
export const PAGE = 200;

/** A bridge's path as this view keys it: the root `""`, no `./`, no slash at an end. */
export const norm = (p) => String(p).split("/").filter((s) => s !== "" && s !== ".").join("/");
/** The path a call carries: the root is `.`. */
export const wire = (p) => (p === "" ? "." : p);
export const parentOf = (p) => p.slice(0, Math.max(0, p.lastIndexOf("/")));
export const join = (dir, name) => (dir === "" ? name : `${dir}/${name}`);

/** What the view shows of the bridge's reflect. `allow`: its paths; null when the reply has only their count. */
export function bridgeShape(r) {
  const root = typeof r["root"] === "string" ? r["root"] : "";
  const allow = dictOf(r["tree"])["allow"];
  return {
    root,
    name: root.split("/").filter((s) => s !== "").pop() ?? "/",
    readonly: r["readonly"] === true,
    allow: allow === undefined && r["allow_count"] !== 0 ? null : stringsOf(allow).map((p) => (norm(p) === "" ? "the whole folder" : norm(p))),
    count: typeof r["allow_count"] === "number" ? r["allow_count"] : 0,
    broken: typeof r["root_error"] === "string" ? r["root_error"] : "",
  };
}

/** A listing's entries: folders first, then by name. */
export function sorted(files) {
  const order = (f) => (f["type"] === "dir" ? 0 : 1);
  return (Array.isArray(files) ? files : [])
    .filter((f) => typeof dictOf(f)["name"] === "string")
    .sort((a, b) => order(a) - order(b) || (a["name"] < b["name"] ? -1 : a["name"] > b["name"] ? 1 : 0));
}

/** What a `list` reply means: {entries}, or {why}. */
export function listing(reply) {
  const why = refusalOf(reply);
  return why === "" ? { entries: sorted(reply["files"]), why } : { entries: [], why };
}

/** Folder `path` as it is drawn: null until it is listed. `lists`: a listing by folder; `open`: the open folders;
 *  `most`: how many entries of a folder are drawn, past the first page. */
export function folderOf(path, lists, open, most) {
  const l = lists[path];
  if (l === undefined) return null;
  const shown = l.entries.slice(0, most[path] ?? PAGE);
  return {
    path,
    why: l.why,
    count: l.entries.length,
    more: Math.min(PAGE, l.entries.length - shown.length),
    rows: shown.map((f) => {
      const at = join(path, f["name"]);
      const dir = f["type"] === "dir";
      const opened = dir && open.includes(at);
      const size = !dir && typeof f["size"] === "number" && f["size"] >= 0 ? sizeText(f["size"]) : "";
      return { path: at, name: f["name"], dir, open: opened, size, inside: opened ? folderOf(at, lists, open, most) : null };
    }),
  };
}

/** The folders to list again after the bridge's event `ev`: the one it happened in, and the path itself when it is
 *  one of `held`. */
export function touched(ev, held) {
  if (dictOf(ev)["type"] !== "changed" || typeof ev["path"] !== "string") return [];
  const at = norm(ev["path"]);
  return [...new Set([parentOf(at), at])].filter((p) => held.includes(p));
}

// end pure

//   inputs     lists (the last `list` of each folder shown), open (the open folders), most, place (this folder in the
//              page's own files: "" the same one; null: not among them)
//   outputs    folder (`folderOf` the root)
//   commands   toggle(path), more(path), openFile(path)
//   services   agent (+ call: list, watch_path, unwatch_path), page (+ stat, open)
export class BridgeVM extends ReadingVM {
  lists = signal({});
  open = signal([]);
  most = signal({});
  place = signal(null);
  folder = computed(() => folderOf("", this.lists.value, this.open.value, this.most.value));
  /** the folders followed: what reads each */
  #held = new Map();
  /** the last `watch_path` of each: an `unwatch_path` waits for its answer, or it could come first and undo nothing */
  #asked = new Map();
  /** the folder and the allowed paths the listings are of */
  #of = "";

  constructor(ctx) {
    super(ctx, { shape: bridgeShape, args: { detail: "full" } });
  }

  start() {
    this.own(this.agent.on((ev) => this.heard(ev)));
    this.own(() => this.#letGo());
    if (typeof this.page.onReconnect === "function") this.own(this.page.onReconnect(() => this.#back()));
    return super.start();
  }

  /** The reflect came: another folder, or other allowed paths, are followed and listed anew. */
  took(reply) {
    super.took(reply);
    const s = this.shown.peek();
    if (s === null) {
      this.#of = "";
      return;
    }
    const now = JSON.stringify([s.root, s.allow, s.broken]);
    if (now === this.#of) return;
    this.#of = now;
    if (!this.#held.has("")) this.#hold("");
    this.#follow();
    void this.#findPlace(s.root);
  }

  heard(ev) {
    const held = [...this.#held.keys()];
    // the bridge holds one watch for all pages: let go by another one, it is asked for again
    if (dictOf(ev)["type"] === "unwatch_path" && held.includes(norm(ev["path"]))) return void this.#watch(norm(ev["path"]));
    const again = touched(ev, held);
    for (const p of again) void this.#held.get(p).read();
    // another `root` or `allow` is told as changes of the entries
    if (again.length > 0) void this.read();
  }

  /** A press on entry `path`: a folder opens or closes, a file opens on the page. What it is, is asked of the listing
   *  now: the same name may have been the other when its row was first drawn. */
  press(path) {
    const f = this.lists.peek()[parentOf(path)]?.entries.find((e) => join(parentOf(path), e["name"]) === path);
    if (f?.["type"] === "dir") this.toggle(path);
    else if (f !== undefined) this.openFile(path);
  }

  /** Open folder `path` in place, or close it with what is open in it. */
  toggle(path) {
    if (!this.open.peek().includes(path)) {
      this.open.value = [...this.open.peek(), path];
      this.#hold(path);
      void this.#watch(path);
      return;
    }
    const shut = this.open.peek().filter((p) => p === path || p.startsWith(`${path}/`));
    batch(() => {
      this.open.value = this.open.peek().filter((p) => !shut.includes(p));
      this.lists.value = Object.fromEntries(Object.entries(this.lists.peek()).filter(([p]) => !shut.includes(p)));
    });
    for (const p of shut) this.#drop(p);
  }

  more(path) {
    this.most.value = { ...this.most.peek(), [path]: (this.most.peek()[path] ?? PAGE) + PAGE };
  }

  openFile(path) {
    if (this.place.peek() !== null) this.page.open({ path: join(this.place.peek(), path) });
  }

  #call(payload) {
    return this.agent.call(payload).catch((e) => ({ error: String(e?.message ?? e) }));
  }

  #hold(path) {
    const list = reader(
      () => this.agent.call({ type: "list", path: wire(path) }),
      (r) => {
        if (!this.disposed && this.#held.get(path) === list) this.lists.value = { ...this.lists.peek(), [path]: listing(r) };
      },
    );
    this.#held.set(path, list);
  }

  /** Followed first, then listed: what comes in between is in the listing. */
  #watch(path) {
    const list = this.#held.get(path);
    const on = this.#call({ type: "watch_path", path: wire(path) });
    this.#asked.set(path, on);
    return on.then(() => (this.disposed ? undefined : list.anew()));
  }

  #follow() {
    for (const p of this.#held.keys()) void this.#watch(p);
  }

  /** The page's socket is back: the folders are followed again, and a place it did not hear of is asked again. */
  #back() {
    this.#follow();
    const root = this.shown.peek()?.root;
    if (this.place.peek() === null && root !== undefined) void this.#findPlace(root);
  }

  #drop(path) {
    this.#held.delete(path);
    const on = this.#asked.get(path);
    this.#asked.delete(path);
    void Promise.resolve(on).then(() => {
      if (!this.#held.has(path) && this.agent.gone?.() !== true) void this.#call({ type: "unwatch_path", path: wire(path) });
    });
  }

  #letGo() {
    for (const p of [...this.#held.keys()]) this.#drop(p);
  }

  /** Where the page's own files hold this folder. */
  #findPlace(root) {
    if (typeof this.page.stat !== "function") return Promise.resolve();
    return this.page.stat([root]).then(
      ([at]) => {
        if (!this.disposed && this.shown.peek()?.root === root) this.place.value = at?.dir === true ? at.path : null;
      },
      () => {},
    );
  }
}

const FOLDER = "M2 4.5a1 1 0 0 1 1-1h3l1.5 1.5H13a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1z";
const FILE = "M4.5 2.5h4.5l3 3V13a.5.5 0 0 1-.5.5h-7a.5.5 0 0 1-.5-.5V3a.5.5 0 0 1 .5-.5zM9 2.5v3h3";
const TWISTY = "M6 4l4 4-4 4";

function glyph(path, cls) {
  const e = el("span", { class: cls, "aria-hidden": "true" });
  e.innerHTML = `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="${path}"/></svg>`;
  return e;
}

function entry(row, vm, opens) {
  const inside = [row.dir ? glyph(TWISTY, "tw") : el("span", { class: "tw" }), glyph(row.dir ? FOLDER : FILE, "gl"), el("span", { class: "nm" }, row.name), row.size === "" ? null : el("span", { class: "sz", part: "entry-size" }, row.size)];
  const part = `entry:${row.path}`;
  if (row.dir) return el("button", { class: "ent", type: "button", part, title: row.name, "aria-expanded": String(row.open), onclick: () => vm.press(row.path) }, inside);
  if (opens) return el("button", { class: "ent", type: "button", part, title: `Open ${row.name}`, onclick: () => vm.press(row.path) }, inside);
  return el("div", { class: "ent", part, title: row.name }, inside);
}

function folder(f, vm, opens) {
  if (f.why !== "") return refused("This folder could not be listed.", f.why);
  if (f.count === 0) return empty("This folder is empty.");
  return el(
    "ul",
    { class: "ents" },
    f.rows.map((r) => el("li", { part: `at:${r.path}` }, entry(r, vm, opens), r.inside === null ? null : folder(r.inside, vm, opens))),
    f.more === 0 ? null : el("li", { part: `rest:${f.path}` }, el("button", { class: "av-do", type: "button", part: `more:${f.path}`, onclick: () => vm.more(f.path) }, `Show ${f.more} more`)),
  );
}

function allowed(s) {
  if (s.allow === null) return `${s.count} ${s.count === 1 ? "path" : "paths"}`;
  return s.allow.length === 0 ? "nothing" : pills(s.allow.map((p) => ({ key: p, text: p })));
}

export function draw(s, vm) {
  const f = vm.folder.value;
  const entries = () => {
    if (s.broken !== "") return refused("This folder is not served.", s.broken);
    if (s.count === 0) return empty("No path is allowed, so this agent shows no file.");
    return f === null ? null : folder(f, vm, vm.place.value !== null);
  };
  const known = s.broken === "" && s.count > 0 && f !== null && f.why === "";
  return [
    head({ title: s.name, pills: [{ key: "access", text: s.readonly ? "Read only" : "Read and write" }] }),
    facts([
      { key: "root", label: "Folder", value: pathText(s.root) },
      { key: "allow", label: "Allowed", value: allowed(s) },
    ]),
    section({ key: "entries", title: "Entries", count: known ? f.count : null }, entries()),
  ];
}

const CSS = `
.ents{list-style:none}
.ents .ents{margin-left:15px;padding-left:6px;border-left:1px solid var(--fc-color-line-faint)}
.ents .av-empty,.ents .av-refused{margin:2px 0 6px 28px}
.av .ent{display:flex;align-items:center;gap:7px;width:100%;min-height:30px;padding:3px 8px 3px 4px;border-radius:var(--fc-radius-control);text-align:left}
.av button.ent:hover{background:var(--fc-color-surface-hover)}
.ent span{flex:none}
.ent .tw{width:14px;height:14px;color:var(--fc-color-text-muted)}
.ent .gl{width:16px;height:16px;color:var(--fc-color-text-muted)}
.ent svg{display:block;width:100%;height:100%}
.ent[aria-expanded=true] .tw{transform:rotate(90deg)}
.ent .nm{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ent[aria-expanded] .nm{font-weight:600}
.ent .sz{color:var(--fc-color-text-muted);font-size:12px;font-variant-numeric:tabular-nums}
.ents .av-do{margin:4px 0 6px 28px}
`;

export const mount = (ctx) => mountView(ctx, new BridgeVM(ctx), draw, CSS);
