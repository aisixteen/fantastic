import { connect } from "./index.ts";
import { mountCanvas, stateOf } from "../bundles/canvas/canvas.ts";
import { readShell } from "../bundles/shell.ts";
import { bootSkin, installSkin } from "../bundles/skin/apply.ts";
import { tok } from "../bundles/skin/css.ts";

// THE CANVAS PAGE'S BOOT: `…/canvas_page/file/index.html?canvas=<id>` opens ONE
// canvas (no `?canvas`: `canvas_root`). One socket to it, its `state`, its DOM;
// then its own events keep the page. No picker, no list, no Home.

/** The canvas a page URL's query opens: `?canvas=<id>`, else `canvas_root`. */
export function canvasFromQuery(search: string): string {
  const id = new URLSearchParams(search).get("canvas")?.trim();
  return id !== undefined && id !== "" ? id : "canvas_root";
}

/** The canvas refused or could not be read: said in place of the canvas. */
function refused(why: string): void {
  const box = document.createElement("p");
  box.className = "host-refused";
  box.textContent = `The canvas could not open — ${why}.`;
  box.style.cssText = `position:fixed;inset:0;display:grid;place-content:center;font:14px ${tok("font.family.sans")};color:${tok("color.text.cool")};background:${tok("color.page.bg")}`;
  document.body.replaceChildren(box);
}

export async function boot(): Promise<void> {
  // THE SKIN FIRST: the shell's backdrop and its stock skin, before anything awaits;
  // a malformed shell flag is said in place of the canvas
  try {
    readShell();
  } catch (e) {
    document.body.textContent = (e as Error).message;
    throw e;
  }
  const first = bootSkin();
  installSkin(first.name, first.skin);
  const canvas = canvasFromQuery(location.search);
  const { ws, bus } = connect(canvas);
  let state: ReturnType<typeof stateOf>;
  try {
    state = stateOf(await ws.call(canvas, { type: "state" }), canvas);
  } catch (e) {
    refused((e as Error).message);
    return;
  }
  await mountCanvas({ ws, bus, canvas, mount: document.body, state });
}

if (typeof document !== "undefined" && typeof location !== "undefined") void boot();
