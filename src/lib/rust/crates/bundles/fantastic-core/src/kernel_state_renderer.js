// THE KERNEL ROOT'S renderer (`export function mount(ctx)`, #1464): the kernel's name, its work folder, its store, the
// agent that keeps its records and the folder they are in, and how many agents it holds, by kind.
//
// All of it is one reflect, whole (`detail: full`: its tree names each agent's kind). What the root answers to the
// operator alone (its version, its connected kernels, whether its records land) and what the page has no line for (the
// table of running calls, `ps`) is not in that reply, so it is not here.
//
// The root tells of its own children only. An agent made or gone further down, and the root's own record, are told by
// the agent list of this kernel (`tree_changed`, one event for the whole tree), found in the tree by its kind.
import { ReadingVM, dictOf, el, empty, facts, head, mountView, pathText, section } from "@fantastic/client/agent_view.js";

export const PARTS = ["kind:", "kind-count"];

// pure

const LIST = "agents.tools";

const textOf = (v) => (typeof v === "string" ? v : "");

/** Every agent under `node`, itself not. */
export function below(node) {
  const kids = dictOf(node)["children"];
  return (Array.isArray(kids) ? kids : []).flatMap((c) => [dictOf(c), ...below(c)]);
}

/** How many of `agents` there are of each kind: the most first, then by name. */
export function kindsOf(agents) {
  const n = new Map();
  for (const a of agents) n.set(textOf(a["handler_module"]), (n.get(textOf(a["handler_module"])) ?? 0) + 1);
  return [...n]
    .map(([module, count]) => ({ module, name: module === "" ? "no kind" : module.replace(/\.tools$/, ""), count }))
    .sort((a, b) => b.count - a.count || (a.name < b.name ? -1 : 1));
}

/** What the view shows of the root's reflect; "" for what the reply does not have. `work`: the work folder; `store`: the
 *  agent that holds the kernel's calls; `keeper`: the file agent that writes the records, `folder` its folder (a loader
 *  below the root names its own); `ram`: a root that names no keeper; `list`: the agent list, which tells of changes. */
export function kernelShape(r) {
  const agents = below(r["tree"]);
  const id = textOf(r["id"]);
  const keeper = textOf(r["store_id"]);
  return {
    id,
    name: textOf(r["display_name"]) || id,
    about: textOf(r["description"]),
    work: textOf(r["workdir"]),
    store: textOf(r["memory_store_id"]),
    keeper,
    folder: textOf(r["root"]) || textOf(agents.find((a) => keeper !== "" && a["id"] === keeper)?.["root"]),
    ram: keeper === "" && r["parent_id"] === null,
    list: textOf(agents.find((a) => a["handler_module"] === LIST)?.["id"]),
    count: agents.length,
    kinds: kindsOf(agents),
  };
}

// end pure

//   inputs, outputs, commands   those of `ReadingVM`
//   services                    agent (ctx.agent: reflect, on), page (ctx.page: watch, onReconnect)
export class KernelVM extends ReadingVM {
  /** the agent list followed, and the way out */
  #list = "";
  #off = null;

  constructor(ctx) {
    super(ctx, { shape: kernelShape, args: { detail: "full" }, events: ["agent_created", "agent_deleted", "agent_updated"] });
    this.own(() => this.#off?.());
  }

  took(reply) {
    super.took(reply);
    const s = this.shown.peek();
    if (s !== null && s.list !== this.#list) this.#follow(s.list);
  }

  #follow(id) {
    this.#off?.();
    this.#list = id;
    this.#off = id === "" || typeof this.page.watch !== "function" ? null : this.page.watch(id, (ev) => {
      if (ev?.type === "tree_changed") void this.read();
    });
    // what changed before it was followed is in the next reading
    if (this.#off !== null) void this.read();
  }
}

/** The rows of facts: those the reply answers. */
export function rowsOf(s) {
  const own = s.folder === "@state";
  return [
    { key: "id", label: "Id", value: s.id === s.name ? "" : s.id },
    { key: "work", label: "Work folder", value: s.work },
    { key: "store", label: "Calls kept by", value: s.store },
    { key: "keeper", label: "Records kept by", value: s.ram ? "nobody: they are in memory only" : s.keeper, plain: s.ram },
    { key: "folder", label: "Records kept in", value: own ? "the state folder" : s.folder, plain: own },
  ].filter((f) => f.value !== "");
}

export function draw(s) {
  const rows = rowsOf(s);
  return [
    head({ title: s.name, sub: s.about }),
    rows.length === 0 ? null : facts(rows.map((f) => ({ ...f, value: pathText(f.value) }))),
    section(
      { key: "agents", title: "Agents", count: s.count },
      s.count === 0
        ? empty("This kernel holds no other agent.")
        : el("ul", { class: "av-card kinds" }, s.kinds.map((k) => el("li", { part: `kind:${k.module}` }, el("span", { class: k.module === "" ? null : "mono" }, k.name), el("b", { part: "kind-count" }, String(k.count))))),
    ),
  ];
}

const CSS = `
.kinds{list-style:none;display:grid;grid-template-columns:repeat(auto-fill,minmax(200px,1fr));gap:0 24px}
.av ul.kinds{padding:6px 14px}
.kinds li{display:flex;align-items:baseline;gap:12px;min-width:0;padding:5px 0}
.kinds span{flex:1;min-width:0;overflow-wrap:anywhere}
.kinds b{font-weight:600;font-variant-numeric:tabular-nums;color:var(--fc-color-text-bright)}
`;

export const mount = (ctx) => mountView(ctx, new KernelVM(ctx), draw, CSS);
