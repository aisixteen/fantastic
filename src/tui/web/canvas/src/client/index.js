// THE ONE BASE THIN CLIENT: the canvas page and every product
// page (team's) use it, served as `client/index.js`. It holds no agents, no
// handlers, no records, no grants and no routing of its own: one socket to the
// page's canvas (`ws.js`), the page bus (`bus.js`) and the renderer mount
// (`renderers.js`). Everything an agent does happens in the kernel, through the
// agents' own verbs.

import { Bus } from "./bus.js";
import { Ws, socketUrl } from "./ws.js";

export { Bus, channelName } from "./bus.js";
export { Ws, socketUrl } from "./ws.js";
export { Renderers, blobLoader, measure } from "./renderers.js";
export { agentUrl, openAgentPage } from "./agent_page.js";
export { decodeFrame, encodeFrame, FrameError } from "./frame.js";
export { ViewModel, batch, computed, effect, signal, untracked, view } from "./vm.js";

/** One socket to `canvasId`'s `web_ws` leg and the page bus of that canvas. */
export function connect(canvasId, o = {}) {
  const loc = o.location ?? location;
  const ws = new Ws({ url: socketUrl(loc, canvasId), canvas: canvasId, ...(o.socket !== undefined ? { socket: o.socket } : {}) });
  return { canvas: canvasId, ws, bus: new Bus(canvasId, o.bus) };
}
