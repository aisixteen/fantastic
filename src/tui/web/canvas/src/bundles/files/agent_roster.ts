import { isRefusal, said } from "./file_bridge.ts";
import type { AgentInfo } from "./agent_index.ts";

// THE CANVAS'S AGENTS, as the tree's agent rows. A tree cell reflects ITS CANVAS (its
// `$parent`): `reflect` with the full tree answers the canvas and everything below
// it, each node with its id, handler and display name. The roster is that answer,
// the canvas itself left out. Runs one at a time; a request that lands while it runs
// makes it run once more.

/** The canvas's own `reflect {tree: all, detail: full}`. */
export type ReflectParent = () => Promise<unknown>;

export class AgentRoster {
  /** the agents below the canvas, by id */
  readonly byId = new Map<string, AgentInfo>();
  /** why the canvas could not be reflected (said on the agents' group), or null */
  error: string | null = null;
  done = false;
  private running: Promise<void> | null = null;
  private again = false;

  private readonly reflect: ReflectParent;
  private readonly after: () => void;

  constructor(reflect: ReflectParent, after: () => void) {
    this.reflect = reflect;
    this.after = after;
  }

  request(): Promise<void> {
    if (this.running !== null) {
      this.again = true;
      return this.running;
    }
    this.running = (async (): Promise<void> => {
      try {
        do {
          this.again = false;
          try {
            this.take(await this.reflect());
          } catch (err) {
            // a call that throws: said, and the next request reflects again
            this.error = `the canvas could not be reflected: ${(err as Error).message}`;
          }
          this.done = true;
          this.after();
        } while (this.again);
      } finally {
        this.running = null;
      }
    })();
    return this.running;
  }

  private take(r: unknown): void {
    this.byId.clear();
    this.error = null;
    if (isRefusal(r)) {
      this.error = said(r);
      return;
    }
    const root = (r as Record<string, unknown> | null)?.["tree"];
    const walk = (n: unknown, top: boolean): void => {
      if (n === null || typeof n !== "object") return;
      const o = n as Record<string, unknown>;
      const id = o["id"];
      if (!top && typeof id === "string" && id !== "") {
        const parent = o["parent_id"];
        this.byId.set(id, {
          id,
          handler: typeof o["handler_module"] === "string" ? o["handler_module"] : "",
          displayName: typeof o["display_name"] === "string" && o["display_name"] !== id ? o["display_name"] : "",
          ...(typeof parent === "string" ? { parentId: parent } : {}),
        });
      }
      if (Array.isArray(o["children"])) for (const c of o["children"]) walk(c, false);
    };
    walk(root, true);
  }
}
