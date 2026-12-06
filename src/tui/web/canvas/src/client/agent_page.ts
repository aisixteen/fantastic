// A PAGE OPENED ON ANY AGENT whose bundle declares a `renderer` (not only a canvas): the
// page draws that agent's renderer, full page, over the one socket `/<id>/ws`. Its URL is
// the page's own with `?canvas=<id>` (the query a canvas page is opened with).
//
// WHO GIVES THE SOURCE. A renderer's source is read by a HOST: an agent whose `web_call`
// answers `renderer {id}` (the canvas does, for the agents under it; an embedder's page
// agent does for its children, with `renderer_of`). The host of the opened agent is the
// nearest of its ancestors (as far as the page's leg may `reflect`) that answers, else the
// agent itself. The client holds no routing: it asks, in that order, and takes the first
// source it is given.

import type { Bus } from "./bus.ts";
import { Renderers } from "./renderers.ts";
import type { Calls, Loader, OpenFn, PageServices } from "./renderers.ts";

/** The URL of the page that opens agent `id`, on the same page file as `loc`. */
export function agentUrl(loc: { pathname: string }, id: string): string {
  return `${loc.pathname}?canvas=${encodeURIComponent(id)}`;
}

const isMap = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
const refused = (v: unknown): boolean => !isMap(v) || typeof v["error"] === "string";
const parentOf = (v: unknown): string | null => (isMap(v) && typeof v["parent_id"] === "string" && v["parent_id"] !== "" ? v["parent_id"] : null);

/** The agent that answers `renderer {id}` with a source: `id`'s nearest ancestor that does
 *  (ancestors are walked by `reflect`'s `parent_id`, as far as one answers), else `id`
 *  itself. Throws what the page says when nobody gives a source. */
export async function rendererHost(calls: Calls, id: string): Promise<string> {
  let r = await calls.reflect(id);
  if (refused(r)) throw new Error(`${id} cannot be read: ${isMap(r) && typeof r["error"] === "string" ? r["error"] : "no answer"}`);
  const hosts: string[] = [];
  for (let p = parentOf(r); p !== null && !hosts.includes(p) && p !== id; p = parentOf(r)) {
    hosts.push(p);
    r = await calls.reflect(p);
    if (refused(r)) break;
  }
  for (const host of [...hosts, id]) {
    const a = await calls.call(host, { type: "renderer", id });
    if (isMap(a) && typeof a["source"] === "string") return host;
  }
  throw new Error(`${id} has no renderer to draw (nothing answered \`renderer\` for it)`);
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
  const host = await rendererHost(o.calls, o.id);
  const r = new Renderers({ calls: o.calls, bus: o.bus, canvas: host, services: o.services, ...(o.load !== undefined ? { load: o.load } : {}), ...(o.open !== undefined ? { open: o.open } : {}) });
  const el = document.createElement("div");
  el.style.cssText = "position:fixed;inset:0;overflow:hidden";
  o.mount.appendChild(el);
  await r.mount(o.id, el, { name: o.id });
  return r;
}
