import { under } from "./paths.ts";

// AGENT INFO and the folder ↔ id index of the previewer's lookups. The files agent
// never lists `.fantastic`, so no folder is an agent: the index stays empty and the
// agents come from the canvas's reflect (`agent_roster.ts`). Pure.

export interface AgentInfo {
  id: string;
  handler: string;
  displayName: string;
  /** the agent that owns it (the parent_id of its record), when it names one */
  parentId?: string;
}

export class AgentIndex {
  private readonly byPath = new Map<string, AgentInfo>();
  private readonly byId = new Map<string, string>();

  set(path: string, info: AgentInfo): void {
    this.byPath.set(path, info);
    this.byId.set(info.id, path);
  }

  agentAt(path: string): AgentInfo | undefined {
    return this.byPath.get(path);
  }

  folderOf(id: string): string | undefined {
    return this.byId.get(id);
  }

  /** Forget the folder `prefix` and everything below it. */
  drop(prefix: string): void {
    for (const [p, info] of [...this.byPath]) {
      if (!under(p, prefix)) continue;
      this.byPath.delete(p);
      if (this.byId.get(info.id) === p) this.byId.delete(info.id);
    }
  }

  clear(): void {
    this.byPath.clear();
    this.byId.clear();
  }

  paths(): string[] {
    return [...this.byPath.keys()];
  }

  ids(): string[] {
    return [...this.byId.keys()];
  }
}

/** The badge for an agent, by its handler name: ✦ an AI (a backend or `ai_chat`),
 *  ⌨ exec, ▣ a store, ◇ anything else. */
export function badge(handler: string): string {
  if (
    handler === "anthropic_backend.tools" ||
    handler === "ollama_backend.tools" ||
    handler === "responses_backend.tools" ||
    handler === "vllm_backend.tools" ||
    handler === "foundation_models_backend.tools" ||
    handler === "ai_chat.tools"
  )
    return "✦";
  if (handler === "exec_bridge.tools") return "⌨";
  if (
    handler === "ram_store.tools" ||
    handler === "sqlite_store.tools" ||
    handler === "credential_store.tools" ||
    handler === "user_home_store.tools" ||
    handler === "user_store.tools"
  )
    return "▣";
  return "◇";
}
