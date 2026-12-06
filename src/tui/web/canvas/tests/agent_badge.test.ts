import { test } from "node:test";
import assert from "node:assert/strict";
import { badge } from "../src/bundles/files/agent_roster.ts";

test("badge: ✦ for the six AI handlers, ▣ the five stores, ⌨ exec, ◇ else", () => {
  for (const h of ["anthropic_backend.tools", "ollama_backend.tools", "responses_backend.tools", "vllm_backend.tools", "foundation_models_backend.tools", "ai_chat.tools"]) assert.equal(badge(h), "✦", h);
  assert.equal(badge("kernel_state.tools"), "◇");
  for (const h of ["ram_store.tools", "sqlite_store.tools", "credential_store.tools", "user_home_store.tools", "user_store.tools"]) assert.equal(badge(h), "▣", h);
  assert.equal(badge("exec_bridge.tools"), "⌨");
  assert.equal(badge("file_bridge.tools"), "◇");
});
