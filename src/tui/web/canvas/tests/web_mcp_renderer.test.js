import { test } from "node:test";
import assert from "node:assert/strict";
import { cliShape, configFiles, mount } from "../../../bundles/fantastic-web-mcp/src/leg_renderer.js";
import { drawn, withDom } from "./fake_dom.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE CODING CLI'S CONNECTION, ITS OWN VIEW (#1466): the protocol, the config file it writes, the rights it holds.

const CONFIG = { id: "cfg", handler_module: "file_bridge.tools", root: "@self", allow: [".mcp.json"], children: [] };
const REFLECT = {
  id: "cli",
  parent_id: "host",
  protocol: "2025-11-25",
  can: { keys: { call: ["set"] }, board: { create: { who: ["*"], what: { "file_bridge.tools": { root: "*" } } } } },
  tree: { id: "cli", children: [CONFIG] },
};

/** The leg `cli` of the host `host`, whose reflect the test changes in place. */
function make() {
  const now = { reflect: REFLECT };
  const kernel = fakeKernel({ replies: { reflect: () => now.reflect } });
  const page = { ...fakePage(), watch: (id, fn) => kernel.watch(id, fn) };
  return { now, kernel, page, ctx: { id: "cli", agent: fakeAgent(kernel, "cli"), page, reflect: { parent_id: "host" } } };
}
async function open(m) {
  const d = drawn(mount, m.ctx);
  await flush();
  return d;
}
const says = (body, part) => body.parts[part]?.textContent;

test("the protocol, the config file with the file agent that holds it, and the rights by agent", () => {
  assert.deepEqual(cliShape(REFLECT), {
    protocol: "2025-11-25",
    files: [{ path: ".mcp.json", by: "cfg" }],
    broken: "",
    rights: [
      { target: "keys", call: ["set"], update: [], create: [] },
      { target: "board", call: [], update: [], create: ["file_bridge.tools"] },
    ],
  });
  assert.deepEqual(cliShape({}), { protocol: "", files: [], broken: "", rights: [] });
  assert.equal(cliShape({ ...REFLECT, mcp_config_error: "no object" }).broken, "no object");
});

test("only the leg's own file agents hold its config", () => {
  assert.deepEqual(configFiles(undefined), []);
  assert.deepEqual(configFiles({ children: [{ id: "x", handler_module: "ram_store.tools", allow: ["a"] }, { ...CONFIG, allow: undefined }, null] }), []);
});

test("the view: filled, and it follows the record and its own agents", () =>
  withDom(async () => {
    const m = make();
    const { body, unmount } = await open(m);
    assert.deepEqual(m.kernel.sent("cli", "reflect"), [{ type: "reflect", detail: "full" }]);
    assert.equal(says(body, "fact:protocol"), "MCP 2025-11-25");
    assert.equal(says(body, "config:.mcp.json"), ".mcp.json in the folder of its agent cfg");
    assert.equal(says(body, "pill:config"), undefined, "no reflect says that it was written");
    assert.equal(says(body, "section-count"), "2");
    assert.equal(says(body, "right:board"), "may createfile_bridge.tools");

    m.now.reflect = { ...REFLECT, can: { keys: { call: ["set"] } } };
    m.kernel.emit("host", { type: "agent_updated", id: "cli", changed: ["can"] });
    await flush();
    assert.equal(says(body, "section-count"), "1");
    assert.equal(body.parts["right:board"], undefined);

    m.now.reflect = { ...REFLECT, tree: { children: [{ ...CONFIG, allow: ["other.json"] }] } };
    m.kernel.emit("cli", { type: "agent_updated", id: "cfg", changed: ["allow"] });
    await flush();
    assert.equal(says(body, "config:other.json"), "other.json in the folder of its agent cfg");
    assert.equal(body.parts["config:.mcp.json"], undefined);

    m.now.reflect = REFLECT;
    m.page.reconnect();
    await flush();
    assert.equal(says(body, "config:.mcp.json"), ".mcp.json in the folder of its agent cfg");
    unmount();
    assert.equal(body.childNodes.length, 0);
    assert.deepEqual([m.kernel.watching("cli"), m.kernel.watching("host"), m.page.listening()], [0, 0, 0]);
  }));

test("no config, a config that is not right, no right and a refused reading each say so", () =>
  withDom(async () => {
    const m = make();
    m.now.reflect = { id: "cli", protocol: "2025-11-25", tree: { children: [] } };
    const { body } = await open(m);
    assert.equal(says(body, "fact:config"), "None of its own");
    assert.equal(says(body, "view-empty"), "It holds no right on another agent.");
    assert.equal(body.parts["pill:config"], undefined);
    m.now.reflect = { ...REFLECT, mcp_config_error: "the file is no object" };
    m.page.reconnect();
    await flush();
    assert.equal(says(body, "pill:config"), "Config not written");
    assert.equal(says(body, "view-refused"), "The config file could not be written.the file is no object");
    m.now.reflect = { error: "unknown agent" };
    m.page.reconnect();
    await flush();
    assert.equal(says(body, "view-refused"), "This agent could not be read.unknown agent");
    assert.equal(body.parts["fact:config"], undefined);
  }));
