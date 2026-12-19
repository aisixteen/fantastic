import { agentUrl, connect, openAgentPage } from "./index.js";
import { mountCanvas } from "../bundles/canvas/canvas.js";
import { stateOf } from "../bundles/canvas/canvas_state.js";
import { backdropNow, readShell } from "../bundles/shell.js";
import { SkinVM } from "../bundles/skin/skin_vm.js";
import { mountSkin } from "../bundles/skin/skin_view.js";
import { BackgroundVM } from "../bundles/backgrounds/background_vm.js";
import { tok } from "../bundles/skin/css.js";
import { glOwner } from "../bundles/canvas/gl_host.js";
import { mountTerminal } from "../bundles/terminal_view/terminal_view.js";

// THE CANVAS PAGE'S BOOT: `…/canvas_page/file/index.html?canvas=<id>` opens ONE
// canvas. The URL names it: the shell serves the main canvas's URL (the root's `canvas_id`,
// #1125) and the page has no default of its own. One socket to it, its `state`, its DOM;
// then its own events keep the page. No picker, no list, no Home.
//
// The id may name ANY agent whose bundle declares a `renderer`: a canvas (its `reflect`
// says `canvas.tools`) is drawn as the canvas; any other is drawn by its own renderer,
// full page (`openAgentPage`), and `ctx.page.open(id)` opens another agent at its URL.

/** The canvas bundle's `handler_module`: the one agent this page draws itself. */
const CANVAS_BUNDLE = "canvas.tools";

/** The canvas a page URL's query opens: `?canvas=<id>`; `null` when the URL names none. */
export function canvasFromQuery(search) {
  const id = new URLSearchParams(search).get("canvas")?.trim();
  return id !== undefined && id !== "" ? id : null;
}

/** The canvas refused or could not be read: said in place of the canvas. */
function refused(why) {
  const box = document.createElement("p");
  box.className = "host-refused";
  box.textContent = `The canvas could not open — ${why}.`;
  box.style.cssText = `position:fixed;inset:0;display:grid;place-content:center;font:14px ${tok("font.family.sans")};color:${tok("color.text.cool")};background:${tok("color.page.bg")}`;
  document.body.replaceChildren(box);
}

/** The skin and the background read again on every (re)connect of the page's socket, the first
 *  open included, and when the server dropped live events (#845): what changed while the page
 *  heard nothing shows. Returns the end of it. */
export function readOnOpen(ws, skin, background) {
  return ws.onOpen(() => {
    void skin.read();
    void background.read();
  });
}

/** A page service only the canvas page hosts. */
function nope(name) {
  throw new Error(`ctx.page.${name}: this page draws one agent; the canvas page hosts it`);
}

export async function boot() {
  // THE SHELL FIRST: its backdrop picks the stock skin the page shows when the skin agent's
  // record names none; a malformed shell flag is said in place of the canvas
  try {
    readShell();
  } catch (e) {
    document.body.textContent = e.message;
    throw e;
  }
  const canvas = canvasFromQuery(location.search);
  if (canvas === null) {
    refused("the page URL names no canvas (`?canvas=<id>`)");
    return;
  }
  const { ws, bus } = connect(canvas);
  // the page's skin and background: one view-model each over its agent (the blueprint's `skin`
  // and `background`, #845), owned here and handed to the views
  const skin = new SkinVM({ kernel: ws, backdrop: backdropNow() });
  mountSkin(document, skin);
  const background = new BackgroundVM({ kernel: ws });
  readOnOpen(ws, skin, background);
  // the page's ONE GL host and ONE terminal atlas (the terminal's WebGL addon draws through the
  // shared context): owned here, handed to whichever page draws them
  const gl = glOwner(skin);
  const terminal = (ctx, env) => mountTerminal(ctx, { skin, ...env });
  // THE PAGE HOST'S OWN OPEN: an agent is opened at its URL (a path has no meaning here)
  const open = (target) => {
    if (typeof target !== "string") throw new Error(`this page opens agents by id; no mounter took {path: ${JSON.stringify(target.path)}}`);
    location.assign(agentUrl(location, target));
  };
  let state;
  try {
    // the skin is drawn before any view: its agent's reply first (a skin it cannot give is said in place of the canvas)
    const [here, noSkin] = await Promise.all([ws.reflect(canvas), skin.read()]);
    if (noSkin !== null) {
      refused(noSkin);
      return;
    }
    if (here !== null && typeof here === "object" && here["handler_module"] !== CANVAS_BUNDLE && typeof here["error"] !== "string") {
      const services = {
        terminal: () => nope("terminal"),
        gl: () => nope("gl"),
        dock: () => nope("dock"),
        files: () => nope("files"),
        preview: () => nope("preview"),
        onReconnect: (fn) => ws.onOpen(fn),
      };
      await openAgentPage({ calls: ws, bus, id: canvas, mount: document.body, services, skin, open });
      return;
    }
    state = stateOf(await ws.call(canvas, { type: "state" }), canvas);
  } catch (e) {
    refused(e.message);
    return;
  }
  await mountCanvas({ ws, bus, canvas, mount: document.body, state, open, skin, background, terminal, gl });
}

if (typeof document !== "undefined" && typeof location !== "undefined") void boot();
