import { ViewModel, batch, computed, signal } from "../../client/vm.js";
import { readAgain } from "../../client/ws.js";
import { insert, members, normalize } from "./dock.js";
import { bookWith, columnsKey, columnsOf, columnsRead, dockedOf, dropSteps, isGroup, marksOf, onlyAgent, outSteps, releaseSteps, swept } from "./dock_state.js";

// THE DOCK'S VIEW-MODEL (#1100, MVVM): the canvas's view groups, as what the page knows of them.
// The rules are `dock.js` and `dock_state.js` (pure); `dock_page.js` draws it.
//
//   inputs     book (group -> its layout tree: read once, then each `layout` event of the group),
//              cells (the canvas's cells now), hover (the drop zone under the pointer),
//              colTree (the column view's tree; null: the view is not col)
//   outputs    docked (member -> group: those cells' own frames are not drawn), marks (the same,
//              as the sidebar hears it), colsOn
//   commands   track(cells), reread(), drop(id, target, zone), dropped(items, x, y), out(d), over(x, y),
//              end(), tell(), columns(ids), editColumns(tree)
//   services   ws (the page's socket: watch, reflect, call), canvas (its id), store, cells()
//              (the canvas's cells), ask(payload), toast(text), land(items, x, y), group() (the
//              `group` preset a new view group is made from), redraw(), tell(marks), dnd

export class DockVM extends ViewModel {
  book = signal(new Map());
  cells = signal(new Map());
  hover = signal(null);
  colTree = signal(null);

  docked = computed(() => dockedOf(this.book.value, this.cells.value));
  marks = computed(() => marksOf(this.docked.value));
  colsOn = computed(() => this.colTree.value !== null);

  #watching = new Map();
  #issued = new Set();
  #saved;

  constructor({ ws, canvas, store = null, cells, ask, toast, land, group, redraw, tell, dnd }) {
    super();
    this.ws = ws;
    this.canvas = canvas;
    this.store = store;
    this.nowCells = cells;
    this.ask = ask;
    this.say = toast;
    this.land = land;
    this.group = group;
    this.redraw = redraw;
    this.post = tell;
    this.dnd = dnd;
    this.#saved = this.#read();
    this.own(() => {
      for (const off of this.#watching.values()) off();
      this.#watching.clear();
    });
  }

  #read() {
    try {
      return columnsRead(this.store?.getItem(columnsKey(this.canvas)) ?? "");
    } catch {
      return null;
    }
  }

  title(id) {
    return this.nowCells().get(id)?.display_name || id;
  }

  // ─── the groups' layouts ───

  /** Group `group`'s layout is `tree`: the canvas redraws, the sidebar hears the marks. */
  setTree(group, tree, quiet) {
    this.book.value = bookWith(this.book.value, group, tree);
    if (!quiet) this.redraw();
    this.tell();
  }

  #follow(group) {
    this.#watching.set(
      group,
      this.ws.watch(group, (p) => p["type"] === "layout" && this.setTree(group, normalize(p["layout"]), false)),
    );
    this.#layoutOf(group);
  }

  #layoutOf(group) {
    void this.ws.reflect(group).then((r) => {
      // a cut read says nothing of the layout: the reconnect reads it again
      if (!this.disposed && this.#watching.has(group) && !readAgain(r)) this.setTree(group, normalize(r?.layout), false);
    });
  }

  /** The page's reconnect: a `layout` event may have been missed, so each followed group is read again. */
  reread() {
    for (const group of this.#watching.keys()) this.#layoutOf(group);
  }

  /** The cells now: the groups among them are followed, those gone dropped; the members whose cell is gone are swept out. Returns member -> group. */
  track(cells) {
    for (const c of cells.values()) if (isGroup(c) && !this.#watching.has(c.id)) this.#follow(c.id);
    let book = this.book.value;
    for (const [id, off] of [...this.#watching]) {
      if (cells.has(id)) continue;
      off();
      this.#watching.delete(id);
      book = bookWith(book, id, null);
    }
    batch(() => {
      this.book.value = book;
      this.cells.value = cells;
    });
    for (const [group, kept] of swept(book, cells)) {
      const key = `${group}:${JSON.stringify(kept)}`;
      // the layout without the gone member is written; a group left with fewer than two
      // members is deleted by its canvas on that update (the page deletes nothing itself)
      if (!this.#issued.has(key)) {
        this.#issued.add(key);
        // no member left is no layout to write: one leaves, which says the group is alone
        void this.ws.call(group, kept !== null ? { type: "layout", layout: kept } : { type: "undock", id: members(book.get(group))[0] });
      }
    }
    return this.docked.value;
  }

  /** The sidebar hears which cells are docked. */
  tell() {
    this.post(this.marks.value);
  }

  // ─── a drop: its steps, run in order ───

  async run(steps) {
    for (const s of steps) {
      if (s.kind === "say") this.say(s.text);
      else if (s.kind === "land") this.land([{ kind: "agent", id: s.id }], s.x, s.y);
      else if (s.kind === "create") {
        const r = await this.ask(s.payload);
        if (typeof r?.id === "string") this.setTree(r.id, s.layout, false);
      } else {
        const r = await this.ws.call(s.group, s.kind === "undock" ? { type: "undock", id: s.id } : { type: "dock", id: s.id, target: s.target, zone: s.zone });
        if (typeof r?.error === "string") this.say(`✕ ${r.error}`);
      }
    }
  }

  async #dropNow(id, target, zone) {
    const cols = this.colTree.value;
    if (cols !== null && members(cols).includes(id) && members(cols).includes(target)) return this.editColumns(insert(cols, target, zone, id));
    const cells = this.nowCells();
    const docked = this.docked.value;
    // the group preset is read only for a drop that makes a new group: a dock into a group
    // that is there needs none
    const makes = dropSteps(docked, cells, id, target, zone, {}).some((s) => s.kind === "create");
    return this.run(dropSteps(docked, cells, id, target, zone, makes ? await this.group() : null));
  }

  /** `id` dropped on `target` at `zone`; a failure is said (a socket down mid-drop), never an unhandled rejection. */
  drop(id, target, zone) {
    return this.#dropNow(id, target, zone).catch((e) => this.say(`✕ ${e instanceof Error ? e.message : String(e)}`));
  }

  /** Tree rows dropped at a screen point: on a cell or a leaf they dock there; on empty canvas they land as before, the members among them leaving their groups first. */
  async dropped(items, x, y) {
    const id = onlyAgent(items);
    const h = id === null ? null : this.dnd.hit(x, y, id);
    this.end();
    if (h !== null) return this.drop(id, h.id, h.zone);
    await this.run(releaseSteps(this.docked.value, items));
    return this.land(items, x, y);
  }

  /** A leaf or a tab dragged out of a group's box. */
  out(d) {
    return this.run(outSteps(this.docked.value, d.id, d));
  }

  /** A drag is over screen point (x, y): the zone under it shows. */
  over(x, y) {
    this.hover.value = this.dnd.over(x, y, null);
  }

  end() {
    this.dnd.end();
    this.hover.value = null;
  }

  // ─── THE COLUMN VIEW as a dock: one root `split row` of every shown cell ───

  /** THE ONE SWITCH POINT of the column view: `ids` are the cells drawn as columns (null: the view is not col). */
  columns(ids) {
    if (ids === null) {
      this.colTree.value = null;
      return;
    }
    const tree = columnsOf(this.colTree.value ?? this.#saved, ids);
    if (JSON.stringify(tree) !== JSON.stringify(this.colTree.value)) this.colTree.value = tree;
  }

  /** The column tree edited (a tab picked, a split resized): kept for the next time. */
  editColumns(next) {
    this.colTree.value = next;
    this.#saved = next;
    try {
      this.store?.setItem(columnsKey(this.canvas), JSON.stringify(next));
    } catch {
      /* the choice lasts as long as the page */
    }
  }
}

// THE VIEW GROUP'S OWN VIEW-MODEL: its `layout` (the reflect, then each `layout` event; read again on a
// reconnect), and the edit of it, which is the group's own verb. Services: agent (the group's
// `ctx.agent`), onReconnect (the page's).
export class GroupVM extends ViewModel {
  tree;

  constructor({ agent, reflect, onReconnect = () => () => {} }) {
    super();
    this.agent = agent;
    this.tree = signal(normalize(reflect?.layout));
    this.own(agent.on((p) => p["type"] === "layout" && (this.tree.value = normalize(p["layout"]))));
    this.own(
      onReconnect(() =>
        agent.reflect().then((r) => {
          if (!this.disposed && !readAgain(r)) this.tree.value = normalize(r?.layout);
        }),
      ),
    );
  }

  /** The tree edited by the person (a tab picked, a split resized): the group is told. */
  edit(tree) {
    void this.agent.call({ type: "layout", layout: tree });
  }
}
