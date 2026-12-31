// THE CANVAS PAGE'S renderer (`export function mount(ctx)`, #1467): the address the page is served at, the canvases it
// opens, each a link, and the files it serves. The page itself is never opened in here.
//
// The files are this agent's reflect. The canvases are the `canvases` of the canvas this view is shown on, read as the
// page's own connection (`ctx.page.canvases`). They are read again when a canvas comes, goes or gets another name: each
// listed canvas is followed, as only a canvas makes a canvas under it. The new name of a canvas is told to its parent, so
// that of the main canvas shows at the next read. The address is on the server this page came
// from: that one web host serves every agent of the kernel that has files.
import { ReadingVM, el, empty, facts, head, mountView, pathText, reader, refusalOf, refused, section, stringsOf } from "@fantastic/client/agent_view.js";
import { signal } from "@fantastic/client/vm.js";

export const PARTS = ["canvas:", "canvas-name", "canvas-main"];

// pure

const CANVAS_BUNDLE = "canvas.tools";

/** Where agent `id` serves its page, for a page at `loc`; a canvas is named after it (`linkOf`). */
export const addressOf = (loc, id) => `${loc.origin}/${id}/file/index.html`;

/** The link that opens canvas `canvas` on the page at `address`. */
export const linkOf = (address, canvas) => `${address}?canvas=${encodeURIComponent(canvas)}`;

/** The served files by the folder they are in at the top, in the order of their names: `{folder, count}`; `top`: the
 *  names of the files in none. */
export function servedOf(files) {
  const names = stringsOf(files);
  const folders = new Map();
  for (const n of names.filter((n) => n.includes("/"))) {
    const folder = n.slice(0, n.indexOf("/"));
    folders.set(folder, (folders.get(folder) ?? 0) + 1);
  }
  return {
    count: names.length,
    top: names.filter((n) => !n.includes("/")).sort(),
    folders: [...folders].map(([folder, count]) => ({ folder, count })).sort((a, b) => (a.folder < b.folder ? -1 : 1)),
  };
}

/** The canvases a `canvases` reply names, and why there are none to show when it was refused. */
export function canvasesOf(reply) {
  const why = refusalOf(reply);
  const all = why === "" && Array.isArray(reply["canvases"]) ? reply["canvases"] : [];
  return { why, list: all.filter((c) => typeof c?.id === "string").map((c) => ({ id: c.id, name: String(c.name ?? c.id), main: c.main === true })) };
}

/** Whether event `ev` of a canvas or of its parent changes the list `ids`: a canvas made, a listed one gone or changed. */
export function changes(ev, ids) {
  if (ev?.type === "agent_created") return ev.agent?.handler_module === CANVAS_BUNDLE;
  return (ev?.type === "agent_deleted" || ev?.type === "agent_updated") && ids.includes(ev.id);
}

//   inputs     canvases (the last list; null: not read yet)
//   outputs    shown ({address, served})
//   commands   start()
//   services   agent, page (canvases, watch, onReconnect), loc (the page's location)
export class PageVM extends ReadingVM {
  canvases = signal(null);
  #followed = new Map();

  constructor(ctx, loc) {
    super(ctx, { args: { tree: "none" }, shape: (r) => ({ address: addressOf(loc, ctx.id), served: servedOf(r["files"]) }) });
    this.list = reader(() => ctx.page.canvases(), (r) => {
      if (!this.disposed) this.#took(canvasesOf(r));
    });
  }

  start() {
    this.own(() => this.#follow([]));
    this.own(this.page.onReconnect(() => void this.list.anew()));
    void this.list.read();
    return super.start();
  }

  #took(now) {
    if (JSON.stringify(now) !== JSON.stringify(this.canvases.peek())) this.canvases.value = now;
    // what changed before a canvas was followed is in the next list
    if (now.why === "" && this.#follow(now.list.map((c) => c.id))) void this.list.read();
  }

  /** Follow the canvases `ids` and no other; whether one is new. */
  #follow(ids) {
    for (const [id, off] of [...this.#followed]) {
      if (ids.includes(id)) continue;
      this.#followed.delete(id);
      off();
    }
    const fresh = ids.filter((id) => !this.#followed.has(id));
    for (const id of fresh) {
      this.#followed.set(id, this.page.watch(id, (ev) => {
        if (changes(ev, [...this.#followed.keys()])) void this.list.read();
      }));
    }
    return fresh.length > 0;
  }
}

/** The mark of a link that opens beside this page. */
function away() {
  const e = el("span", { class: "aw", "aria-hidden": "true" });
  e.innerHTML = `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M6 4h6v6M12 4l-8 8"/></svg>`;
  return e;
}

const canvasLink = (address, c) =>
  el(
    "li",
    { part: `at:${c.id}` },
    el(
      "a",
      { class: "cv", part: `canvas:${c.id}`, href: linkOf(address, c.id), target: "_blank", rel: "noopener", title: `Open ${c.name} in a new tab` },
      el("span", { class: "nm", part: "canvas-name" }, c.name),
      c.main ? el("span", { class: "av-pill", part: "canvas-main" }, "main") : null,
      el("span", { class: "id mono" }, c.id),
      away(),
    ),
  );

function canvases(now, address) {
  if (now === null) return null;
  if (now.why !== "") return refused("The canvases could not be read.", now.why);
  if (now.list.length === 0) return empty("There is no canvas to open.");
  return el("ul", { class: "av-card cvs" }, now.list.map((c) => canvasLink(address, c)));
}

const filesText = (n) => `${n} ${n === 1 ? "file" : "files"}`;

function served(s) {
  if (s.count === 0) return empty("It serves no file.");
  const rows = s.folders.map((f) => ({ key: `folder:${f.folder}`, label: `${f.folder}/`, value: filesText(f.count), plain: true }));
  if (s.top.length > 0) rows.unshift({ key: "top", label: "At the top", value: s.top.join(", ") });
  return facts(rows);
}

const draw = (s, vm) => {
  const now = vm.canvases.value;
  return [
    head({ title: "Canvas page", sub: "Shows one canvas in a browser, the one its address names." }),
    facts([{ key: "address", label: "Address", value: pathText(s.address) }]),
    section({ key: "canvases", title: "Canvases", count: now === null || now.why !== "" ? null : now.list.length }, canvases(now, s.address)),
    section({ key: "files", title: "Files it serves", count: s.served.count }, served(s.served)),
  ];
};

const CSS = `
.cvs{list-style:none;overflow:hidden}
.cvs li+li{border-top:1px solid var(--fc-color-line-faint)}
.av a.cv{display:flex;flex-wrap:wrap;align-items:center;gap:2px 10px;padding:9px 14px;color:var(--fc-color-text-primary);text-decoration:none}
.av a.cv:hover{background:var(--fc-color-surface-hover)}
.av a.cv:focus-visible{outline-offset:-2px;border-radius:var(--fc-radius-card)}
.cv .nm{font-weight:600;color:var(--fc-color-text-bright);overflow-wrap:anywhere}
.cv:hover .nm{text-decoration:underline}
.cv .id{margin-left:auto;color:var(--fc-color-text-muted);overflow-wrap:anywhere}
.cv .aw{flex:none;width:14px;height:14px;color:var(--fc-color-text-muted)}
.cv:hover .aw{color:var(--fc-color-text-bright)}
.cv svg{display:block;width:100%;height:100%}
.av [data-part="section:files"] dd:not(.mono){flex-basis:70px}
`;

export const mount = (ctx, loc = location) => mountView(ctx, new PageVM(ctx, loc), draw, CSS);
