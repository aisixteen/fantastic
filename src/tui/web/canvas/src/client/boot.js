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
// canvas, the one the URL names. A bare URL (no `?canvas`) finds one by its bundle (#920):
// the canvas agents in the kernel's tree, the one marked `main: true` on its own record
// first, else the first; the page then reopens at that canvas's URL. Nothing on the root
// names it. One socket to it, its `state`, its DOM; then its own events keep the page.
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

/** The ids of every canvas agent (`canvas.tools`) in a reflected tree, in tree order. */
export function canvasesIn(node, out = []) {
  if (node === null || typeof node !== "object") return out;
  if (node["handler_module"] === CANVAS_BUNDLE && typeof node["id"] === "string") out.push(node["id"]);
  for (const c of Array.isArray(node["children"]) ? node["children"] : []) canvasesIn(c, out);
  return out;
}

/** A bare URL's canvas, found by its bundle (#920): the canvases in the kernel's tree (its
 *  `reflect`), then the list one of them gives (`canvases`, each marked `main` from its own
 *  record): the `main` one, else the first. `null` when the tree holds no canvas. */
export async function findCanvas(calls) {
  const ids = canvasesIn(await calls.reflect("kernel", { tree: "all" }));
  if (ids.length === 0) return null;
  const listed = (await calls.call(ids[0], { type: "canvases" }))?.["canvases"];
  const list = Array.isArray(listed) ? listed : [];
  return (list.find((c) => c?.["main"] === true) ?? list[0])?.["id"] ?? ids[0];
}

/** The skin and background agents a canvas's reflect names (`skin_id`, `background_id`, its
 *  record's, #920); each null when it names none or the reply is not a canvas's. */
export function lookOf(reply) {
  const ok = reply !== null && typeof reply === "object" && reply["handler_module"] === CANVAS_BUNDLE;
  const id = (k) => (ok && typeof reply[k] === "string" && reply[k] !== "" ? reply[k] : null);
  return { skin: id("skin_id"), background: id("background_id") };
}

/** True when `here` (an opened id's reflect) is an agent other than a canvas: the page draws it alone. */
export const isAgentPage = (here) =>
  here !== null && typeof here === "object" && here["handler_module"] !== CANVAS_BUNDLE && typeof here["error"] !== "string";

/** The look the page shows (#920): the opened canvas's (`here`, its reflect); an agent page
 *  shows the look of the canvas a bare URL opens ([`findCanvas`]). */
export async function pageLook(calls, here) {
  if (!isAgentPage(here)) return lookOf(here);
  const found = await findCanvas(calls);
  return found === null ? lookOf(null) : lookOf(await calls.reflect(found));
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
    // a bare URL: a socket under this page's own agent (the path's first segment) finds the
    // canvas by its bundle, and the page reopens at that canvas's URL
    const page = location.pathname.split("/")[1] ?? "";
    const { ws: finder } = connect(page);
    let found = null;
    try {
      found = await findCanvas(finder);
    } catch (e) {
      refused(e.message);
      return;
    }
    if (found === null) {
      refused("the kernel holds no canvas (`canvas.tools`) to open");
      return;
    }
    const url = new URL(location.href);
    url.searchParams.set("canvas", found);
    location.replace(url.toString());
    return;
  }
  const { ws, bus } = connect(canvas);
  // the page's skin and background (#845): one view-model each over the agent the opened
  // canvas's record names (#920, its reflect), owned here and handed to the views
  let here;
  let look;
  try {
    here = await ws.reflect(canvas);
    look = await pageLook(ws, here);
  } catch (e) {
    refused(e.message);
    return;
  }
  if (look.skin === null) {
    refused(here !== null && typeof here === "object" && typeof here["error"] === "string"
      ? `the canvas ${canvas} could not be read: ${here["error"]}`
      : `the canvas ${canvas} names no skin (\`skin_id\`)`);
    return;
  }
  const skin = new SkinVM({ kernel: ws, id: look.skin, backdrop: backdropNow() });
  mountSkin(document, skin);
  const background = new BackgroundVM({ kernel: ws, id: look.background });
  readOnOpen(ws, skin, background);
  // the socket is open already (the look was read through it), so its first open is past:
  // the background is read now, the skin below
  void background.read();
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
    const noSkin = await skin.read();
    if (noSkin !== null) {
      refused(noSkin);
      return;
    }
    if (isAgentPage(here)) {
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
