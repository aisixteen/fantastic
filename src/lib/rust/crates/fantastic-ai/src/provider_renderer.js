// A MODEL PROVIDER'S renderer (#1461), one for every backend: where its requests go (the endpoint, or the command of a
// local engine), its models, the key it names (the store and the ref, never the key), its settings, and what is missing
// for a request.
//
// All of it is the agent's reflect. The record fields a backend works with stand in the mount at the end, put there by
// its crate (`fantastic_ai::provider_renderer`). A backend that does not name `model` there reads it from its server; no
// event tells that it did, so the name shows at the next read. No event tells the end of a request either, so the view
// does not say that one runs. The view has no control: it shows, and follows the record.
import { ReadingVM, dictOf, el, empty, facts, head, mountView, pathText, section, stringsOf } from "@fantastic/client/agent_view.js";

export const PARTS = ["model:", "model-images"];

// pure

/** What a missing field is, for a person: its label and what it is for. */
const NEEDED = {
  endpoint: ["Endpoint", "The address its requests go to."],
  command: ["Command", "The program of the engine, and its arguments."],
  tokenizer: ["Tokenizer", "The tokenizer.json of the engine."],
  credentials: ["Key", "The credential store and the ref its key is read from."],
};

const text = (v) => (typeof v === "string" ? v.trim() : "");
const count = (unit) => (v) => (typeof v === "number" ? `${v.toLocaleString("en-US")} ${unit}` : "");
const plain = (v) => (typeof v === "number" ? String(v) : text(v));

/** The settings shown, as the reflect names them: only these, each only when it has a value. */
const SETTINGS = [
  ["context_window", "Context window", count("tokens")],
  ["num_ctx", "Window loaded", count("tokens")],
  ["max_tokens", "Output budget", count("tokens")],
  ["temperature", "Temperature", plain],
  ["caching", "Caching", plain],
  ["effort", "Effort", plain],
  ["server_dialect", "Server", plain],
  ["kv.slots", "Conversations", count("at once")],
  ["kv.overflow", "When all are in use", plain],
  ["kv.ttl", "Kept idle for", count("s")],
  ["connect_timeout", "Connect limit", count("s")],
  ["read_timeout", "Answer limit", count("s")],
  ["memory_store_id", "Memory store", plain],
];
const at = (r, path) => path.split(".").reduce((v, k) => dictOf(v)[k], r);

/** An address as it may be shown: a name and password in it, and the values of its query, are not. */
export const addressOf = (v) =>
  text(v)
    .replace(/^([a-z][a-z0-9+.-]*:\/\/)[^/?#]*@/i, "$1")
    .replace(/([?&][^=&#]*=)[^&#]*/g, "$1…");

/** A command as it is typed: a piece with a space, or an empty one, in quotes. */
export const commandOf = (v) => stringsOf(v).map((p) => (p === "" || /\s/.test(p) ? JSON.stringify(p) : p)).join(" ");

/** What the view shows of a provider's reflect `r`; `needs`: the fields no request goes out without. */
export function providerShape(r, needs) {
  const [endpoint, command, tokenizer, model] = [addressOf(r["endpoint"]), commandOf(r["command"]), text(r["tokenizer"]), text(r["model"])];
  const c = dictOf(r["credentials"]);
  const key = text(c["store"]) !== "" && text(c["ref"]) !== "" ? { store: text(c["store"]), ref: text(c["ref"]) } : null;
  // the models it lists, its own and its default
  const models = Object.entries(dictOf(r["capabilities"])).map(([name, can]) => ({ name, images: dictOf(can)["images"] === true }));
  const has = { endpoint: endpoint !== "", command: text(stringsOf(r["command"])[0]) !== "", tokenizer: tokenizer !== "", credentials: key !== null };
  return {
    endpoint,
    command,
    tokenizer,
    model,
    key,
    models,
    // a local engine takes no key
    keyed: !needs.includes("command"),
    // its server names the model when the record does not
    served: !needs.includes("model"),
    // (a request takes the model its chat names, so none here is no fault)
    missing: needs.filter((n) => has[n] === false),
    settings: SETTINGS.map(([path, label, say]) => ({ key: path, label, value: say(at(r, path)) })).filter((s) => s.value !== ""),
  };
}

// end pure

const modelRow = (m) => el("li", { part: `model:${m.name}` }, el("span", { class: "mono" }, m.name), m.images ? el("span", { class: "av-pill", part: "model-images" }, "sees images") : null);

export function draw(s) {
  const ready = s.missing.length === 0;
  const where = [
    s.endpoint === "" ? null : { key: "endpoint", label: "Endpoint", value: pathText(s.endpoint) },
    s.command === "" ? null : { key: "command", label: "Command", value: pathText(s.command) },
    s.tokenizer === "" ? null : { key: "tokenizer", label: "Tokenizer", value: pathText(s.tokenizer) },
    !s.keyed || s.missing.includes("credentials") ? null : s.key === null ? { key: "key", label: "Key", value: "none is named", plain: true } : { key: "key", label: "Key", value: [el("span", { class: "mono" }, s.key.ref), " in ", el("span", { class: "mono" }, s.key.store)], plain: true },
  ].filter((f) => f !== null);
  return [
    head({ title: s.model === "" ? "No model of its own" : s.model, pills: [ready ? { key: "state", text: "Configured", tone: "ok" } : { key: "state", text: "Not configured", tone: "warn" }] }),
    ready ? null : section({ key: "missing", title: "Missing", count: s.missing.length }, facts(s.missing.map((n) => ({ key: `missing:${n}`, label: NEEDED[n][0], value: `Not set. ${NEEDED[n][1]}`, plain: true })))),
    where.length === 0 ? null : facts(where),
    section({ key: "models", title: "Models", count: s.models.length }, s.models.length > 0 ? el("ul", { class: "av-card mods" }, s.models.map(modelRow)) : empty(s.served ? "Its server names the model at the first request." : "No model of its own: each chat names one.")),
    s.settings.length === 0 ? null : section({ key: "settings", title: "Settings" }, facts(s.settings)),
  ];
}

const CSS = `
.mods{list-style:none}
.mods li{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:4px 12px;padding:8px 14px;overflow-wrap:anywhere}
.mods li+li{border-top:1px solid var(--fc-color-line-faint)}
.mods .mono{min-width:0}
.mods .av-pill{font-family:var(--fc-font-family-sans)}
`;

/** The mount of a backend: `needs`, the record fields it works with. A new default model is told by the
 *  call that sets it, all else by the record. */
export const mountWith = (needs) => (ctx) =>
  mountView(ctx, new ReadingVM(ctx, { shape: (r) => providerShape(r, needs), args: { tree: "none" }, events: ["set_default_model"] }), draw, CSS);

export const mount = mountWith([/* needs */]);
