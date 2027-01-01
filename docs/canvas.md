# The canvas, agents, bundles and keys

## The canvas

The page is its own kernel in the browser, bridged to the host kernel through the
`canvas_ws` leg. It holds no memory and no AI: every cell is a **view** of a host
agent (a terminal, an AI chat, a python agent, an MCP server), or page-side
content (`html`, `gl`).

- **Double-click** opens the selector, which lists everything that can be placed
  there: a terminal, coding agents found on your `PATH` (`claude`,
  `codex`, `aider`, `opencode`, `fantastic`), `python agent`, `mcp connector`,
  `file tree`, `preview`, `backgrounds`, `user store`, `tips`, and your bundles. Nothing
  floats on the canvas; every surface is a cell.
- **Setting up an AI chat** happens in the chat itself, on the page and in the
  terminal UI alike. A chat whose record names a setup backend
  (`setup_aibackend_id`) and has no `provider_id` begins with it: the chat `lead` of
  a new installation does. It is a script (`setup_backend.tools`), no model. It asks
  for the provider, the address, the key, the model and the settings; you answer with
  a button, its number or its text. Nothing is made before `Apply`, which then sends
  the model one very short request, and the same chat goes on with that model. A key
  is never typed into the chat: it shows a command that reads it hidden. Or give your
  own coding agent the text it shows: it makes the provider over `web/rest`, plain
  HTTP on this computer. Or press `Expose MCP` and connect your coding agent with the
  command it shows (`fantastic mcp`): it is told what is here and how to set up the
  chat. That MCP server is off by default, and off again when the setup is over.
- **To change it later**, or repair a chat that no longer answers, press `setup` under
  the chat, or type `/setup` in it: it says what there is, and you go back or pick what
  to change. A provider that is there already can be picked too: chats share it, and it
  stays while another chat runs on it. A chat given its provider from outside (a file, a
  coding agent, another agent) just works, and has the same button.
- **AI agents** are records, whoever writes them: a chat (`ai_chat.tools`, naming its
  `provider_id`) and its provider (`responses`, `anthropic`, `ollama`, `vllm`…:
  its URL and model), each in `.fantastic/agents/<id>/agent.yaml` with its own
  lines (`can`). A key is the provider's `credentials` (a store and a ref) and
  its `get` line on that store. Nothing is guessed and there are no default
  endpoints. A chat's last line names its backend and model, and shows the context
  in use of its limit, the tokens used, and the share its backend's cache served.
- **Terminals** are `exec_bridge` PTY jobs running your login `$SHELL`, drawn by
  WebGL through one shared GPU context, so hundreds of them stay smooth. Nothing
  starts on its own: after a restart a terminal shows as stopped until you press
  `▶`. A terminal re-attaches to its live job after a reload and redraws.
- **html cells** run sandboxed (null origin) unless `trusted: true`. Their only
  way out is the connector: `fantastic.send`, `emit`, `onMessage`, `watch`. An AI
  builds them with the view's verbs (`reflect` the view with `tier: "detailed"`).
- **Canvases** are flat peers. A canvas node makes another (`reflect` it with `tier: "detailed"`), and
  `?canvas=<node id>` opens it. Its page is a thin client (no kernel of its own)
  and shows only its own subtree. A tab under 768px wide draws the cells as one column, any other
  as the free canvas; the layout moves cells, never the agents.
- **Grants**: every AI under a canvas may call every host agent
  with every verb (god mode). You narrow it with
  `update_agent`.
- **The system block**: `<state>/prompt.md` is every AI's system prompt. Edit
  it, and an AI uses your text once its chat restarts.

## Agents, bundles and keys

- **Python agents**: `create_agent {handler_module: py_agent.tools}` with the
  settings on its own record: `command` (+ `args`), `verbs` (verb to doc), the
  `renderer` (the ES module the canvas mounts in the cell), the program's
  `folder`, and the two agents it goes through: `exec_bridge_id` (an
  `exec_bridge.tools` agent that runs the program; its `allowed`, `cwd`,
  environment and `can` are the program's) and `file_bridge_id` (a
  `file_bridge.tools` agent that serves the folder). Make both in the same
  create, in its `agents`; the exec agent's `can` holds the program agent's id
  with `call: [result]`. A renderer edit redraws every cell in place. An AI makes agents with
  `create_agent` from the bundles `reflect` lists.
- **Keys** live in a credential store (`credential_store.tools`), under a ref
  `<provider>/<host>` that is bound to that host. Where it keeps them is the
  store's own record (`backend`): a 0600 file, the keychain, or the
  environment. Your home is `FANTASTIC_HOME`, or
  `~/.fantastic`, and holds the list of the
  fantastics you registered there (see [Files and keys](../README.md#files-and-keys)).
- **Coding CLIs** connect through `<state>/agents/web/agents/mcp/agents/mcp_config/.mcp.json`, which every start
  writes (`claude --mcp-config <state>/agents/web/agents/mcp/agents/mcp_config/.mcp.json`). The client is the `mcp`
  agent, and each tool call is a kernel task that `ps` lists and MCP
  cancellation stops. While a chat is set up through `Expose MCP`, one that connects
  is that setup's own agent instead (`mcp_setup_id` on the setup backend): it looks at
  every agent and makes the chat's provider, nothing else, and is disconnected when
  the setup is over. Clients connected before it stay as they are.

