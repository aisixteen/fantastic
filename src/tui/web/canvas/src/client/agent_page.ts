// A PAGE OPENED ON ANY AGENT whose bundle declares a `renderer` (not only a canvas): the
// page draws that agent's renderer, full page, over the one socket `/<id>/ws`. Its URL is
// the page's own with `?canvas=<id>` (the query a canvas page is opened with).
//
// THE SOURCE is the kernel's own `renderer {id}` on its root (`kernel`), judged by the
// page leg's line on `id`, as every frame's is.

import type { Bus } from "./bus.ts";
import { Renderers } from "./renderers.ts";
import type { Calls, Loader, OpenFn, PageServices } from "./renderers.ts";

/** The URL of the page that opens agent `id`, on the same page file as `loc`. */
export function agentUrl(loc: { pathname: string }, id: string): string {
  return `${loc.pathname}?canvas=${encodeURIComponent(id)}`;
}

export interface AgentPageOptions {
  calls: Calls;
  bus: Bus;
  /** the opened agent */
  id: string;
  /** where its view is drawn (the page body) */
  mount: HTMLElement;
  services: PageServices;
  load?: Loader;
  /** the page host: takes the opens no mounter took */
  open?: OpenFn;
}

/** Draw agent `id`'s renderer into `mount`. */
export async function openAgentPage(o: AgentPageOptions): Promise<Renderers> {
  const r = new Renderers({ calls: o.calls, bus: o.bus, canvas: o.id, services: o.services, ...(o.load !== undefined ? { load: o.load } : {}), ...(o.open !== undefined ? { open: o.open } : {}) });
  const el = document.createElement("div");
  el.style.cssText = "position:fixed;inset:0;overflow:hidden";
  o.mount.appendChild(el);
  await r.mount(o.id, el, { name: o.id });
  return r;
}
