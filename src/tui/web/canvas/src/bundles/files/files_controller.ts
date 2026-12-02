import { isRefusal, said } from "./file_bridge.ts";
import type { Change, FileBridge, Refusal, WatchHub } from "./file_bridge.ts";
import type { AgentIndex } from "./agent_index.ts";
import type { Selection } from "./files_deps.ts";
import { ancestors, inRoot, norm, parentOf, under, wire } from "./paths.ts";
import { TreeModel } from "./tree_model.ts";
import type { Effect, Entry } from "./tree_model.ts";

// THE TREE'S CONTROLLER — everything the file-tree cell does that is not
// drawing: the model, the bridge calls its effects ask for, the watch holds, the
// selection. No DOM; the tree panel draws from it.

export interface FilesState {
  expanded: string[];
  selected: string | null;
}

export interface FilesCtlOptions {
  bridge: FileBridge;
  hub: WatchHub;
  selfId: string;
  /** keep the state on the cell's record (a reload restores the tree) */
  persist(s: FilesState): void;
  index: AgentIndex;
  /** the agent folders changed on disk: read them again */
  walk(): void;
  /** the selection moved: the previews follow */
  publish(s: Selection): void;
  /** the folder the tree starts at ("" the project; a folder dropped on the canvas is its own tree (#135)) */
  root?: string;
}

const FANTASTIC_PREFIX = ".fantastic/";

export class FilesController {
  readonly model: TreeModel;
  /** the folder the tree starts at: nothing above it is shown */
  readonly root: string;
  /** refusals of listings, by folder (the row's title; a verb passes it through) */
  readonly errors = new Map<string, Refusal>();
  private listener: (() => void) | null = null;
  private disposed = false;
  /** true while `start` is restoring: the record is not saved until it is done */
  private restoring = false;

  readonly o: FilesCtlOptions;

  constructor(o: FilesCtlOptions) {
    this.o = o;
    this.root = o.root ?? "";
    this.model = new TreeModel(this.root);
  }

  /** The cell draws from here whenever the tree changed. */
  onChange(fn: () => void): void {
    this.listener = fn;
  }

  private changed(): void {
    this.listener?.();
  }

  /** Open the root, then bring back what the record remembered. */
  async start(saved: Partial<FilesState>): Promise<void> {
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
      this.o.publish({ path: saved.selected, agent: this.o.index.agentAt(saved.selected)?.id ?? null });
    }
    this.restoring = false;
    this.persist();
    this.changed();
  }

  // ─── effects ──────────────────────────────────────────────────────────

  private async run(fx: Effect[]): Promise<void> {
    // A folder's watch is armed BEFORE its listing is read: the bridge judges a change against
    // the disk as it stood at the arm, so a file made between a listing and a later arm is in
    // neither the listing nor an event (a slow arm, as on macOS, makes that window wide).
    const refused = new Set<string>();
    await Promise.all(fx.filter((e) => e.kind === "watch").map((e) => this.exec(e).then((ok) => { if (!ok) refused.add(e.path); })));
    await Promise.all(fx.filter((e) => e.kind !== "watch" && !(e.kind === "list" && refused.has(e.path))).map((e) => this.exec(e)));
  }

  private async exec(e: Effect): Promise<boolean> {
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
          const why = (err as Error).message;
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
        const r = (await this.o.bridge.call({ type: "list", path: wire(e.path) })) as Record<string, unknown>;
        if (this.disposed) return true;
        if (isRefusal(r)) {
          this.errors.set(e.path, r);
          this.model.listFailed(e.path, said(r));
        } else {
          this.errors.delete(e.path);
          const files = Array.isArray(r["files"]) ? (r["files"] as Array<Record<string, unknown>>) : [];
          const entries: Entry[] = files.map((f) => ({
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

  private onEvent(c: Change): void {
    if (this.disposed) return;
    if ((c.path === ".fantastic" || c.path.startsWith(FANTASTIC_PREFIX)) && (c.kind === "added" || c.kind === "deleted")) this.o.walk();
    void this.run(this.model.changed(c)).then(() => {
      this.persist(); // a change can close a folder on its own
      this.changed();
    });
  }

  // ─── what the cell and the verbs do ───────────────────────────────────

  private persist(): void {
    if (this.restoring) return; // `start` saves once, when the restore is done
    this.o.persist({ expanded: [...this.model.expanded].filter((p) => p !== this.root).sort(), selected: this.model.selected });
  }

  async expand(p: string): Promise<void> {
    await this.run(this.model.expand(p));
    this.persist();
    this.changed();
  }

  async collapse(p: string): Promise<void> {
    await this.run(this.model.collapse(p));
    this.persist();
    this.changed();
  }

  async toggle(p: string): Promise<void> {
    if (this.model.isOpen(p)) await this.collapse(p);
    else await this.expand(p);
  }

  /** Open every folder above `p`, waiting for each listing. False when a folder on the way is not there. */
  async reveal(p: string): Promise<boolean> {
    for (const a of ancestors(p)) {
      if (!under(a, this.root)) continue; // above the root: not in this tree
      if (!this.model.nodes.has(a)) return false;
      await this.expand(a);
      if (this.model.nodes.get(a)!.status === "error") return false;
    }
    return this.model.nodes.has(p);
  }

  select(p: string): void {
    this.model.selected = p;
    this.model.cursor = p;
    this.persist();
    this.o.publish({ path: p, agent: this.o.index.agentAt(p)?.id ?? null });
    this.changed();
  }

  /** An agent with no folder on disk is selected by id alone. */
  selectAgent(id: string): void {
    this.model.selected = null;
    this.o.publish({ path: null, agent: id });
    this.persist();
    this.changed();
  }

  setCursor(p: string | null): void {
    this.model.cursor = p;
    this.changed();
  }

  /** The cell goes away: every watch ends. */
  dispose(): void {
    this.disposed = true;
    this.o.hub.dropAll(this.o.selfId);
    this.model.unmount();
    this.listener = null;
  }
}
