// A CODING CLI'S CONNECTION, its renderer (`export function mount(ctx)`, #1466): the protocol it speaks, the config file
// it writes, and the rights it holds, by agent. A coding CLI calls as this agent, so these are the CLI's own rights.
//
// All of it is the agent's reflect, whole (`detail: full`: its tree names its own file agents with the paths they
// allow). The leg writes one thing, the config, through such a file agent. A file agent that is not the leg's own is
// not told by the reflect, and the tools the leg offers are told by no verb.
import { ReadingVM, dictOf, el, facts, head, mountView, refused, rights, rightsOf, section, stringsOf } from "@fantastic/client/agent_view.js";

export const PARTS = ["config:"];

// pure

/** The files of the leg's own file agents: `{path, by}` each, `by` the file agent. `node`: the leg's tree node. */
export const configFiles = (node) =>
  (Array.isArray(dictOf(node)["children"]) ? node["children"] : [])
    .map(dictOf)
    .filter((c) => c["handler_module"] === "file_bridge.tools" && typeof c["id"] === "string")
    .flatMap((c) => stringsOf(c["allow"]).map((path) => ({ path, by: c["id"] })));

/** What the view shows of the leg's reflect. `broken`: why the config is not right; "" when nothing is wrong. */
export function cliShape(r) {
  return {
    protocol: typeof r["protocol"] === "string" ? r["protocol"] : "",
    files: configFiles(r["tree"]),
    broken: typeof r["mcp_config_error"] === "string" ? r["mcp_config_error"] : "",
    rights: rightsOf(r["can"]),
  };
}

/** The leg's own events that change what is shown: its file agents came, changed or went. */
const EVENTS = ["agent_created", "agent_updated", "agent_deleted"];

// end pure

const file = (f) => el("div", { part: `config:${f.path}` }, el("span", { class: "mono" }, f.path), el("span", { class: "av-sub" }, ` in the folder of its agent ${f.by}`));

const pill = (s) => {
  if (s.broken !== "") return [{ key: "config", text: "Config not written", tone: "error" }];
  return s.files.length === 0 ? [] : [{ key: "config", text: "Config ready", tone: "ok" }];
};

export const draw = (s) => [
  head({ title: "Coding CLI", sub: "A coding CLI calls the agents as this agent, with the rights below.", pills: pill(s) }),
  s.broken === "" ? null : refused("The config file could not be made right.", s.broken),
  facts([
    { key: "protocol", label: "Protocol", value: s.protocol === "" ? "MCP" : `MCP ${s.protocol}` },
    { key: "config", label: "Config file", value: s.files.length === 0 ? "None of its own" : s.files.map(file), plain: true },
  ]),
  section({ key: "rights", title: "Rights", count: s.rights.length }, rights(s.rights)),
];

export const mount = (ctx) => mountView(ctx, new ReadingVM(ctx, { shape: cliShape, args: { detail: "full" }, events: EVENTS }), draw);
