// A CELL'S CLOSE AND ITS HEAD MENU (#133): ✕ HIDES the cell — the canvas lets go
// of its frame, the agent keeps running. Shift+✕ and the head's right-click menu
// DELETE. Pure: the page wires the intents to the canvas's `web_call`s.

/** What a close click or a menu pick does to the cell. */
export type CellIntent = "hide" | "delete" | "export";

/** ✕ hides; Shift+✕ deletes. */
export const closeIntent = (shiftKey: boolean): CellIntent => (shiftKey ? "delete" : "hide");

/** The right-click menu on a cell's head, in order. */
export const CELL_MENU: ReadonlyArray<{ intent: CellIntent; label: string; title: string }> = [
  { intent: "hide", label: "Hide", title: "hide the cell — its agent keeps running" },
  { intent: "delete", label: "Delete", title: "delete the agent (a locked one is refused)" },
  { intent: "export", label: "Export…", title: "write this agent and everything under it as a blueprint folder" },
];

/** The canvas `web_call` Export… sends: the agent and everything under it, as a
 *  blueprint folder at `path` (relative to the running dir). */
export const exportCall = (id: string, path: string): { type: "export"; id: string; path: string } => ({ type: "export", id, path });
