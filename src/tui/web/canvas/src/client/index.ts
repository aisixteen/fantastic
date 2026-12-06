// THE ONE BASE THIN CLIENT (canvas_spec §4): the canvas page and every product
// page (team's) use it, packed alone as `client.min.js`. It holds no agents, no
// handlers, no records, no grants and no routing of its own: one socket to the
// page's canvas (`ws.ts`), the page bus (`bus.ts`) and the renderer mount
// (`renderers.ts`). Everything an agent does happens in the kernel, through the
// canvas's `web_call`.

import { Bus } from "./bus.ts";
import type { BusOptions } from "./bus.ts";
import { Renderers } from "./renderers.ts";
import type { Loader, PageServices, RenderersOptions } from "./renderers.ts";
import { Ws, socketUrl } from "./ws.ts";
import type { SocketFactory } from "./ws.ts";

export { Bus, channelName } from "./bus.ts";
export type { BusListener, ChannelFactory, ChannelLike, ScopedBus } from "./bus.ts";
export { Ws, socketUrl } from "./ws.ts";
export type { SocketFactory, SocketLike } from "./ws.ts";
export { Renderers, blobLoader, measure } from "./renderers.ts";
export type { AgentApi, Calls, EmbedOptions, Fit, FitOptions, GlFn, Loader, MountFn, MountOptions, OpenFn, OpenTarget, PageApi, PageServices, RendererCtx, ServiceOptions, Unmount } from "./renderers.ts";
export { agentUrl, openAgentPage, rendererHost } from "./agent_page.ts";
export type { AgentPageOptions } from "./agent_page.ts";
export { decodeFrame, encodeFrame, FrameError } from "./frame.ts";

export interface Connection {
  canvas: string;
  ws: Ws;
  bus: Bus;
}

export interface ConnectOptions {
  /** where the page is served (default: this page's location) */
  location?: { protocol: string; host: string };
  socket?: SocketFactory;
  bus?: BusOptions;
}

/** One socket to `canvasId`'s `web_ws` leg and the page bus of that canvas. */
export function connect(canvasId: string, o: ConnectOptions = {}): Connection {
  const loc = o.location ?? location;
  const ws = new Ws({ url: socketUrl(loc, canvasId), canvas: canvasId, ...(o.socket !== undefined ? { socket: o.socket } : {}) });
  return { canvas: canvasId, ws, bus: new Bus(canvasId, o.bus) };
}

/** A renderer host on a connection: mount agents' renderers into frame bodies. */
export function mountRenderer(c: Connection, services: PageServices, load?: Loader, placeOf?: RenderersOptions["placeOf"], open?: RenderersOptions["open"]): Renderers {
  return new Renderers({ calls: c.ws, bus: c.bus, canvas: c.canvas, services, ...(load !== undefined ? { load } : {}), ...(placeOf !== undefined ? { placeOf } : {}), ...(open !== undefined ? { open } : {}) });
}
