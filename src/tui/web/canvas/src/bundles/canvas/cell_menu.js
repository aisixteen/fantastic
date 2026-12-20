// A CELL'S CLOSE AND ITS HEAD MENU (#133): ✕ HIDES the cell — the canvas lets go
// of its frame, the agent keeps running. Shift+✕ and the head's right-click menu
// DELETE. Pure: the page wires the intents to the canvas's verbs.

/** ✕ hides; Shift+✕ deletes. */
export const closeIntent = (shiftKey) => (shiftKey ? "delete" : "hide");

/** The right-click menu on a cell's head, in order. */
export const CELL_MENU = [
  { intent: "hide", label: "Hide", title: "hide the cell — its agent keeps running" },
  { intent: "delete", label: "Delete", title: "delete the agent (a locked one is refused)" },
];
