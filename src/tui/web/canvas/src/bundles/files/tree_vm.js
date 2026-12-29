import { ViewModel, computed, signal } from "../../client/vm.js";
import { isRefusal, said } from "./file_bridge.js";
import { ancestors, inRoot, norm, parentOf, under, wire } from "./paths.js";
import { TreeModel } from "./tree_model.js";
import { clicked, dragStarted } from "./tree_marks.js";
import { allHidden } from "./files_deps.js";
import { activationOf, agentRowInput, agentsGroupOf, decoOf, dragItemOf, hostLabelOf, newBadgeOf, rowView, treeRowInput } from "./tree_view.js";
import { rootOf } from "./files_vm.js";

// THE TREE'S VIEW-MODEL (#1100) — everything the file-tree cell does that is not drawing.
//
//   inputs     version (the tree model changed: a listing, a watch event, a pick), filter, marks,
//              anchor (the marked rows, #134 #135); the page's `files` (selection, roster, rev)
//   outputs    rows (the tree's rows), shown (the rows, the agents' group, the head's labels)
//   commands   start, expand, collapse, toggle, reveal, select, selectAgent, setCursor, click,
//              dragStart, dragItems, key, activate, deleteAgent
//   services   bridge + hub (the folder agent's list/read/watch), selfId, persist, publish, files
//
// The tree's rules are `tree_model.js` (rows, expand, listing, keys), `tree_marks.js` and
// `tree_view.js`; this composes them. No DOM.

export class TreeVM extends ViewModel {
  model;
  /** the folder the tree starts at: nothing above it is shown */
  root;
  /** refusals of listings, by folder (the row's title; a verb passes it through) */
  errors = new Map();
  /** true while `start` is restoring: the record is not saved until it is done */
  restoring = false;
  version = signal(0);
  filter = signal("");
  marks = signal([]);
  anchor = signal(null);
  rows = computed(() => {
    this.version.value;
    return this.model.rows(this.filter.value);
  });
  /** the whole tree as drawn: tree rows, the agents' group, the head's labels (no marks: those paint on the rows on screen) */
  shown = computed(() => {
    this.version.value;
    this.files.rev.value;
    const d = this.files.need("tree");
    const filter = this.filter.value;
    const hosts = d.hostRecords();
    const hostIds = hosts.map((r) => String(r["id"]));
    const rows = this.rows.value.map((r) => treeRowInput(r, this.model.nodes.get(r.path)));
    const roster = this.files.roster;
    const group = agentsGroupOf(this.root, roster === null ? null : { done: roster.done, error: roster.error, ids: [...roster.byId.keys()] }, hostIds, filter);
    return {
      rows,
      selected: this.model.selected,
      cursor: this.model.cursor,
      mac: d.mac,
      group: group === null ? null : { title: group.title, rows: group.ids.map((id) => agentRowInput(this.deco(id))) },
      hostLabel: hostLabelOf(hosts.length > 0 ? rootOf(hosts) : null),
      badge: newBadgeOf(d.freshIds()),
    };
  });

  o;
  files;

  constructor(o) {
    super();
    this.o = o;
    this.files = o.files;
    this.root = o.root ?? "";
    this.model = new TreeModel(this.root);
  }

  changed() {
    if (!this.disposed) this.version.value++;
  }

  /** What the page knows of an agent, for its row (`tree_view.js`). */
  deco(id) {
    const d = this.files.need("tree");
    const cells = d.cellsFor(id);
    return decoOf({
      id,
      rec: d.hostRecords().find((r) => String(r["id"]) === id),
      info: this.files.roster?.byId.get(id),
      cells,
      hidden: allHidden(cells, d.isHidden),
      viewed: d.viewed() === id,
      fresh: d.fresh(id),
    });
  }

  /** Open the root, then bring back what the record remembered. */
  async start(saved) {
    this.restoring = true;
    await this.expand(this.root);
    const open = (saved.expanded ?? []).filter((p) => typeof p === "string" && inRoot(p) && under(p, this.root) && p !== this.root);
    for (const p of open.sort((a, b) => a.split("/").length - b.split("/").length)) {
      if (this.disposed) return;
      const parent = parentOf(p);
      if (!this.model.isOpen(parent) || !this.model.nodes.has(p)) continue; // a folder that went away
      await this.expand(p);
    }
    if (typeof saved.selected === "string" && inRoot(saved.selected) && under(saved.selected, this.root) && this.model.nodes.has(saved.selected)) {
      this.model.selected = saved.selected;
      this.model.cursor = saved.selected;
      this.o.publish({ path: saved.selected, agent: null });
    }
    this.restoring = false;
    this.persist();
    this.changed();
  }

  // ─── effects ──────────────────────────────────────────────────────────

  async run(fx) {
    // A folder's watch is armed BEFORE its listing is read: the bridge judges a change against
    // the disk as it stood at the arm, so a file made between a listing and a later arm is in
    // neither the listing nor an event (a slow arm, as on macOS, makes that window wide).
    const refused = new Set();
    await Promise.all(fx.filter((e) => e.kind === "watch").map((e) => this.exec(e).then((ok) => { if (!ok) refused.add(e.path); })));
    await Promise.all(fx.filter((e) => e.kind !== "watch" && !(e.kind === "list" && refused.has(e.path))).map((e) => this.exec(e)));
  }

  async exec(e) {
    if (this.disposed) return true;
    switch (e.kind) {
      case "unwatch":
        this.o.hub.drop(e.path, this.o.selfId);
        return true;
      case "watch":
        try {
          await this.o.hub.hold(e.path, this.o.selfId, (c) => this.onEvent(c));
        } catch (err) {
          // not live is not a tree: close the folder and say why on its row
          const why = err.message;
          await this.run(this.model.collapse(e.path));
          this.persist();
          const n = this.model.nodes.get(e.path);
          if (n !== undefined) {
            n.status = "error";
            n.error = why;
          }
          this.errors.set(e.path, { error: why, reason: "watch_refused" });
          this.changed();
          return false;
        }
        return true;
      case "list": {
        const r = await this.o.bridge.call({ type: "list", path: wire(e.path) });
        if (this.disposed) return true;
        if (isRefusal(r)) {
          this.errors.set(e.path, r);
          this.model.listFailed(e.path, said(r));
        } else {
          this.errors.delete(e.path);
          const files = Array.isArray(r["files"]) ? r["files"] : [];
          const entries = files.map((f) => ({
            name: String(f["name"]),
            path: norm(String(f["path"])),
            type: f["type"] === "dir" ? "dir" : "file",
            ...(typeof f["size"] === "number" ? { size: f["size"] } : {}),
          }));
          await this.run(this.model.listed(e.path, entries));
        }
        // a listing that no longer has a folder closed it: save that too
        this.persist();
        this.changed();
        return true;
      }
    }
  }

  onEvent(c) {
    if (this.disposed) return;
    void this.run(this.model.changed(c)).then(() => {
      this.persist(); // a change can close a folder on its own
      this.changed();
    });
  }

  // ─── what the cell and the verbs do ───────────────────────────────────

  persist() {
    if (this.restoring) return; // `start` saves once, when the restore is done
    this.o.persist({ expanded: [...this.model.expanded].filter((p) => p !== this.root).sort(), selected: this.model.selected });
  }

  async expand(p) {
    await this.run(this.model.expand(p));
    this.persist();
    this.changed();
  }

  async collapse(p) {
    await this.run(this.model.collapse(p));
    this.persist();
    this.changed();
  }

  async toggle(p) {
    if (this.model.isOpen(p)) await this.collapse(p);
    else await this.expand(p);
  }

  /** Open every folder above `p`, once each listing is in. False when a folder on the way is not there. */
  async reveal(p) {
    for (const a of ancestors(p)) {
      if (!under(a, this.root)) continue; // above the root: not in this tree
      if (!this.model.nodes.has(a)) return false;
      await this.expand(a);
      if (this.model.nodes.get(a).status === "error") return false;
    }
    return this.model.nodes.has(p);
  }

  select(p) {
    this.model.selected = p;
    this.model.cursor = p;
    this.persist();
    this.o.publish({ path: p, agent: null });
    this.changed();
  }

  /** An agent is selected by id alone (it has no folder the tree shows). */
  selectAgent(id) {
    this.model.selected = null;
    this.o.publish({ path: null, agent: id });
    this.persist();
    this.changed();
  }

  setCursor(p) {
    this.model.cursor = p;
    this.changed();
  }

  setFilter(text) {
    this.filter.value = text;
  }

  // ─── the rows: marks, clicks, drag, keys (#134, #135) ─────────────────

  /** What a plain activation of an agent's row does (`tree_view.js` decides it). */
  activate(id) {
    const d = this.files.need("tree");
    const act = activationOf(this.deco(id), d.cellsFor(id));
    if (act === null) return;
    if ("view" in act) d.view(act.view, false);
    else d.open(act.open);
  }

  /** The first agent the head's "new" badge counts (null with none). */
  firstFresh() {
    return this.files.need("tree").freshIds()[0] ?? null;
  }

  deleteAgent(id) {
    this.files.need("tree").deleteAgent(id);
  }

  /** A click on a row (`r`: {key, path, agent}) in `part` (`del`, `go`, `tw` or `row`), by Shift or ⌘/Ctrl: the marks, then the selection. */
  click(r, part, mods) {
    if (part === "del" && r.agent !== undefined) return this.deleteAgent(r.agent);
    if (part === "go" && r.agent !== undefined) return this.activate(r.agent);
    if (r.path !== null && part === "tw") return void this.toggle(r.path);
    const { rows, group } = this.views([]);
    const order = [...rows, ...(group === null ? [] : group.rows)].map((x) => x.key);
    const c = clicked({ marks: this.marks.value, anchor: this.anchor.value }, r.key, order, mods);
    this.marks.value = c.next.marks;
    this.anchor.value = c.next.anchor;
    if (c.effect === "none") return;
    if (r.path !== null) this.select(r.path);
    else if (r.agent !== undefined) this.selectAgent(r.agent);
  }

  dblClick(r) {
    if (r.agent !== undefined) return this.activate(r.agent);
    if (r.path !== null) void this.toggle(r.path);
  }

  /** A drag starts on the row `key`: the marks stay when it is among them, else it alone. */
  dragStart(key) {
    if (this.marks.value.includes(key)) return;
    const m = dragStarted({ marks: this.marks.value, anchor: this.anchor.value }, key);
    this.marks.value = m.marks;
    this.anchor.value = m.anchor;
  }

  /** The items a drag takes: the marked rows that can be dragged. */
  dragItems() {
    const { rows, group } = this.views([]);
    const marks = this.marks.value;
    const items = [];
    for (const v of [...rows, ...(group === null ? [] : group.rows)]) {
      const it = v.draggable ? dragItemOf(v.kind ?? undefined, v.path ?? undefined, v.agent ?? undefined) : null;
      if (it !== null && marks.includes(v.key)) items.push(it);
    }
    return items;
  }

  /** The rows as the view draws them, from the marks (`tree_view.js` `rowView`). */
  views(marks) {
    const s = this.shown.value;
    const m = { selected: s.selected, cursor: s.cursor, marks, mac: s.mac };
    const rows = s.rows.map((r) => rowView(r, m));
    const group = s.group === null ? null : { title: s.group.title, rows: s.group.rows.map((r) => rowView(r, m)) };
    return { rows, group };
  }

  /** A key on the tree: the cursor moves and its effect runs. False for a key the tree does not take. */
  key(k, shift) {
    const rows = this.model.rows(this.filter.value);
    const at = this.model.key(rows, this.model.cursor ?? this.model.selected, k, shift);
    if (!["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Home", "End", "Enter"].includes(k)) return false;
    this.setCursor(at.cursor);
    const fx = at.effect;
    if (fx === undefined) return true;
    if (fx.kind === "expand") void this.expand(fx.path);
    else if (fx.kind === "collapse") void this.collapse(fx.path);
    else this.select(fx.path);
    return true;
  }

  /** The cell goes away: every watch ends. */
  dispose() {
    if (this.disposed) return;
    super.dispose();
    this.o.hub.dropAll(this.o.selfId);
    this.model.unmount();
  }
}
