# `connectors/` — an outside service as an agent, measured at its wire

No model. Each test runs a scripted fake of the outside service and drives the
kernel's own connector agent on the rust host (the PACKAGED host, every
call through `web_rest`), checking what crosses the wire.

| test | what it measures |
|---|---|
| `mcp_client` (E95) | a remote MCP server (protocol 2026-07-28, or a legacy 2025-11-25 one through `initialize` + its session) as an agent: `server/discover` + every page of `tools/list` → the agent's verbs (`reflect mcp part=docs`, built from each tool's schema; unservable tools skipped and named); a call's arguments → `tools/call` with `Mcp-Name` / `Mcp-Param-*`; every result mapping (text, `isError` → error, `structuredContent`, an image → the reply's raw `bytes` with a later one `omitted`, an SSE answer, `input_required`, unknown `resultType`, a stream with no response, -32602, an unknown tool); the static key — an env-backed credential ref — as `Authorization: Bearer` on EVERY request, never in the ledger nor in any file of the state folder; `mcp` holds `creds: {call: [get]}`, and an agent with no line gets the unknown answer from `creds` and `mcp`; a record without `credentials` sends none (401 → `unauthorized`) |
| `mail` (E355) | a mailbox as an agent, against a stand-in IMAP and SMTP server: `list` and `fetch` (the text, an attached file's bytes); a `send` holds a question with the recipients, the subject and the text, and nobody connects to the SMTP side before the person's answer; the asking agent's own yes and a recipient outside `send_allow` are refused; the person's no sends nothing, the yes sends that one mail; the password in no reply, not in the ledger, in no file of the state folder |

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --group connectors --lanes 999
# one probe, directly
RUNTIME=rust cargo run --manifest-path e2e/Cargo.toml --locked -- probe e2e/tests/connectors/E95_mcp_client
```
