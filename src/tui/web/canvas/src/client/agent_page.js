// A PAGE OPENED ON ANY AGENT whose bundle declares a `renderer` (not only a canvas): the
// page draws that agent's renderer, full page, over the one socket `/<id>/ws`. Its URL is
// the page's own with `?canvas=<id>` (the query a canvas page is opened with).
//
// THE SOURCE is the kernel's own `renderer {id}` on its root (`kernel`), judged by the
// page leg's line on `id`, as every frame's is.

import { Renderers } from "./renderers.js";

/** The URL of the page that opens agent `id`, on the same page file as `loc`. */
export function agentUrl(loc, id) {
  return `${loc.pathname}?canvas=${encodeURIComponent(id)}`;
}

/** Draw agent `id`'s renderer into `mount`. `o.skin` is the page's skin view-model (the entrypoint's,
 *  as the canvas page gets it): `ctx.page.skin` reads its token block. */
export async function openAgentPage(o) {
  const { skin } = o;
  const services = {
    ...o.services,
    get skin() {
      return skin.text.value;
    },
  };
  const r = new Renderers({ calls: o.calls, bus: o.bus, canvas: o.id, services, ...(o.load !== undefined ? { load: o.load } : {}), ...(o.open !== undefined ? { open: o.open } : {}) });
  const el = document.createElement("div");
  el.style.cssText = "position:fixed;inset:0;overflow:hidden";
  o.mount.appendChild(el);
  await r.mount(o.id, el, { name: o.id });
  return r;
}
