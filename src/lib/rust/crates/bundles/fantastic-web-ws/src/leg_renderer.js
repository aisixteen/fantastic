// A PAGE CONNECTION'S renderer (`export function mount(ctx)`, #1465): what it serves (the address it mounts on its web
// host) and the rights it holds, by agent. Every open page calls as this agent, so these are the page's own rights.
//
// The address is `get_routes`' answer, the rights are in the reflect. The agent does not tell which pages are
// connected, so the view does not either.
import { ReadingVM, dictOf, facts, head, mountView, pathText, refusalOf, rights, rightsOf, section } from "@fantastic/client/agent_view.js";
import { wasCut } from "@fantastic/client/ws.js";

// pure

/** What the view shows of a reading: the reflect, with `get_routes`' answer as `routes`. `path`: the address, "" when it
 *  was not told (`why`); `any`: it serves the page of any agent (its address has a place for the agent's id). */
export function legShape(r) {
  const list = dictOf(r["routes"])["routes"];
  const path = (Array.isArray(list) ? list : []).map((x) => dictOf(x)["path"]).find((p) => typeof p === "string") ?? "";
  return {
    host: typeof r["parent_id"] === "string" ? r["parent_id"] : "",
    path,
    any: path.includes("{"),
    why: path === "" ? refusalOf(r["routes"]) || "it names no address" : "",
    rights: rightsOf(r["can"]),
  };
}

/** The reflect of `agent` with its routes. An answer the socket cut off is the answer of both. */
export async function readLeg(agent) {
  const [reply, routes] = await Promise.all([agent.reflect({ tree: "none" }), agent.call({ type: "get_routes" }).catch((e) => ({ error: String(e?.message ?? e) }))]);
  if (refusalOf(reply) !== "") return reply;
  return wasCut(routes) ? routes : { ...reply, routes };
}

// end pure

export const draw = (s) => [
  head({ title: "Page connection", sub: "Every page that is open here calls the agents as this agent, with the rights below." }),
  facts([
    { key: "address", label: "Address", value: s.path === "" ? `Not known: ${s.why}` : pathText(s.path), plain: s.path === "" },
    ...(s.path === "" ? [] : [{ key: "serves", label: "Serves", value: s.any ? "The page of any agent, by its id" : "Pages at this address only", plain: true }]),
    ...(s.host === "" ? [] : [{ key: "host", label: "Web host", value: s.host }]),
  ]),
  section({ key: "rights", title: "Rights", count: s.rights.length }, rights(s.rights)),
];

export const mount = (ctx) => mountView(ctx, new ReadingVM(ctx, { shape: legShape, ask: () => readLeg(ctx.agent) }), draw);
