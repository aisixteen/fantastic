import { WatchHub, agentBridge, agentChanges } from "./file_bridge.js";
import { filesVM } from "./files_deps.js";
import { mountTreePanel } from "./tree_panel.js";
import { TreeVM } from "./tree_vm.js";
import { inRoot, norm } from "./paths.js";

// THE FILE TREE as a page service (`ctx.page.files(ctx, o)`, waves §7): a folder
// agent's renderer (`file_bridge.tools`, `view: folder`) gets the project's folder
// — or the folder `o.root` names — live, drawn in its shadow root. Every listing
// and watch is a verb of the renderer's own agent; its `changed` events keep the
// tree live. The view-model is `tree_vm.js`; the drawing, the marks and the drag are `tree_panel.js`.
//
//   o.root      the folder the tree starts at ("" the project)
//   o.state     {expanded, selected} to bring back
//   o.persist   called with the state whenever it changes (the renderer keeps it)

const str = (v) => (typeof v === "string" && v !== "" ? v : undefined);

export function mountFiles(ctx, o = {}) {
  const root = norm(str(o["root"]) ?? "");
  if (!inRoot(root)) {
    ctx.body.textContent = `file tree: its root '${root}' is outside the project`;
    return () => {};
  }
  const saved = o["state"] ?? {};
  const persist = typeof o["persist"] === "function" ? o["persist"] : () => {};
  const bridge = agentBridge(ctx.agent);
  // the head over this view says what it is, where it stands for a part of the project the folder
  ctx.page.head?.({ state: "", label: root === "" ? "file tree" : root });
  const files = filesVM("tree_panel");
  files.ensureRoster();
  const vm = new TreeVM({
    bridge,
    hub: new WatchHub(bridge, agentChanges(ctx.agent), ctx.page.onReconnect),
    selfId: ctx.id,
    persist,
    publish: (s) => files.select(s),
    root,
    files,
  });
  const off = mountTreePanel(vm, ctx.body);
  void vm.start({
    expanded: Array.isArray(saved.expanded) ? saved.expanded : [],
    ...(typeof saved.selected === "string" ? { selected: saved.selected } : {}),
  });
  return () => {
    off();
    vm.dispose();
  };
}
