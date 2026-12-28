# E62 · mcp_server — an MCP server added from the canvas

Runs as a case of E68's group (#925), its last: `case.rs` is run by `../E68_html_bundle/probe.rs` on the
group's one launch (a bare canvas; the reset before it deletes what E61 placed). Each check name starts
with `E62: `. Run: `fantastic-e2e --id E62` (the whole group).

Scripted, no model (`costs: free`). The server is the lib's fake (E95,
protocol 2026-07-28), which refuses any request without the key. The key is records, as
a user writes them (#1165): once `add_mcp` made the agent, the host is stopped and the
agent's `credentials` and `get` line, the page's key store's file backend and ref, and the
key file are written; the host starts again.

**PASS** when every check holds:

| check | what |
|---|---|
| form | the double-click's `mcp connector` tile asks for the server (an add form in a frame, or the page asking) |
| agent_under_canvas | `add_mcp` (the canvas's own verb) makes an `mcp_client.tools` agent under `canvas_root` |
| view · view_url · view_server · view_tools · form_gone | the form gives way to the agent's renderer: its url, the server's name, its tools (not the agent's own verbs) |
| relisted | ⟳ asks the server for its tools again |
| tool_answers · bearer_every_time | a tool answers through the agent; every request once its key is in the records carried `Authorization: Bearer <key>` |
