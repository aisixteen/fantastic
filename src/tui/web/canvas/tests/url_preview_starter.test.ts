import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// THE URL PREVIEW (owner, round 2): no page-only cell — a py_agent whose RENDERER holds
// the <iframe>. Its renderer frames the agent's URL, follows its `url` emits and sends
// the address bar through its own web_call.

const DIR = new URL("../../../starters/url_preview/", import.meta.url);

class Node {
  attrs: Record<string, string> = {};
  value = "";
  title = "";
  onclick: (() => unknown) | null = null;
  onkeydown: ((e: { key: string }) => unknown) | null = null;
  getAttribute(k: string): string | null {
    return this.attrs[k] ?? null;
  }
  setAttribute(k: string, v: string): void {
    this.attrs[k] = v;
  }
}

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

test("the_renderer_frames_the_agents_url_and_follows_it", async () => {
  const { mount } = (await import(new URL("renderer.js", DIR).href)) as { mount: (ctx: unknown) => () => void };
  const nodes: Record<string, Node> = { f: new Node(), u: new Node(), go: new Node() };
  const body = { innerHTML: "" };
  const sent: Array<Record<string, unknown>> = [];
  let ear: ((ev: Record<string, unknown>) => void) | null = null;
  let off = false;
  const ctx = {
    body,
    root: { getElementById: (id: string) => nodes[id] },
    agent: {
      call: async (p: Record<string, unknown>) => {
        sent.push(p);
        return p["type"] === "url" ? { url: "http://127.0.0.1:3001/" } : { url: p["url"] };
      },
      on: (fn: (ev: Record<string, unknown>) => void) => {
        ear = fn;
        return () => void (off = true);
      },
    },
  };
  const unmount = mount(ctx);
  assert.match(body.innerHTML, /<iframe id="f"/, "the renderer's own iframe");
  await flush();
  assert.equal(nodes["f"]!.getAttribute("src"), "http://127.0.0.1:3001/", "the agent's URL, asked through its web_call");
  (ear as unknown as (ev: Record<string, unknown>) => void)({ type: "url", url: "https://example.org/" });
  assert.equal(nodes["f"]!.getAttribute("src"), "https://example.org/", "an `open` elsewhere redraws it");
  nodes["u"]!.value = " http://127.0.0.1:8000/ ";
  await nodes["go"]!.onclick!();
  assert.deepEqual(sent[sent.length - 1], { type: "open", url: "http://127.0.0.1:8000/" }, "the address bar goes through web_call `open`");
  unmount();
  assert.ok(off, "its ear ends with it");
});

test("the_bundle_is_a_py_agent_with_a_renderer_and_matching_verbs", () => {
  const yaml = readFileSync(new URL("bundle.yaml", DIR), "utf8");
  const py = readFileSync(new URL("agent.py", DIR), "utf8");
  assert.match(yaml, /^base: py_agent$/m);
  assert.match(yaml, /^ {2}renderer: renderer\.js$/m);
  for (const verb of ["open", "url"]) {
    assert.match(yaml, new RegExp(`^  ${verb}: \\{doc:`, "m"), `${verb} declared`);
    assert.match(py, new RegExp(`"${verb}": `), `${verb} served`);
  }
});
