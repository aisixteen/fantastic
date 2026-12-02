import { WatchHub, agentBridge, agentChanges } from "./file_bridge.ts";
import type { FilesState } from "./files_controller.ts";
import { mountTreePanel } from "./tree_panel.ts";
import { inRoot, norm } from "./paths.ts";
import type { RendererCtx, ServiceOptions, Unmount } from "../../client/renderers.ts";

// THE FILE TREE as a page service (`ctx.page.files(ctx, o)`, waves §7): a folder
// agent's renderer (`file_bridge.tools`, `view: folder`) gets the project's folder
// — or the folder `o.root` names — live, drawn in its shadow root. Every listing
// and watch is the renderer's own agent's `web_call`; its `changed` events keep the
// tree live. The drawing, the marks and the drag are `tree_panel.ts`.
//
//   o.root      the folder the tree starts at ("" the project)
//   o.state     {expanded, selected} to bring back
//   o.persist   called with the state whenever it changes (the renderer keeps it)

const str = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);

export function mountFiles(ctx: RendererCtx, o: ServiceOptions = {}): Unmount {
  const root = norm(str(o["root"]) ?? "");
  if (!inRoot(root)) {
    ctx.body.textContent = `file tree: its root '${root}' is outside the project`;
    return () => {};
  }
  const saved = (o["state"] ?? {}) as Partial<FilesState>;
  const persist = typeof o["persist"] === "function" ? (o["persist"] as (s: FilesState) => void) : () => {};
  const bridge = agentBridge(ctx.agent);
  const panel = mountTreePanel({
    bridge,
    hub: new WatchHub(bridge, agentChanges(ctx.agent)),
    selfId: ctx.id,
    root,
    mount: ctx.body,
    persist,
  });
  void panel.start({
    expanded: Array.isArray(saved.expanded) ? saved.expanded : [],
    ...(typeof saved.selected === "string" ? { selected: saved.selected } : {}),
  });
  return () => panel.dispose();
}
