# `kernel_bridges` (E118) — two kernels, bridged

Free: no model. Two PACKAGED kernels, both spawned and driven over `web_rest`: the
host of `RUNTIME` and a peer (a second kernel of the same runtime). Each holds a
`ws_bridge` (`br`) dialing the other's `web_ws` leg (`/ws/ws`) and a `file_bridge`
(`fb`, root `data/`), so both directions run — the runtime's bridge as the client
and the runtime's `web_ws` as the server.

What it proves, per direction: the bridge is up on create; `forward` reflect returns
the remote root (by its id: the root's guid is the operator's alone, never on a reflect
over a leg); `forward write` lands on the remote disk; `read_stream`
pulled to `eof` across the bridge is byte-equal (raw bytes, REST octet leg); a
BINARY ws frame calling `br forward write_stream` lands its raw body on the remote
disk byte-equal; `watch_remote` re-emits the remote file_bridge's `changed` event on
the local bridge with `src`; an agent the remote ws leg holds no grant for is reachable by
the remote's operator, and refused `unauthorized` across the bridge: a known bug (#763,
the far side does not judge the call by its leg's lines yet), kept as an expected failure
that fails once it is fixed.

Then the runtime's bridge alone: a bridge to a dead port fails `boot` bounded and
refuses `forward` `not_connected`; killing the peer flips `connected:false` and a
`forward` is refused promptly; the peer back on the same port is redialled by the bridge
itself, with no `reconnect` sent, and `forward` reaches it; `reconnect` then boots it anew.

`relay_connector`: both kernels' connectors dial a stub relay
(it routes the relay's `send`→`event`, text and binary frames kept) with the password read
from their `creds` store (`X-Fantastic-Auth`) and the `fantastic.relay.v1`
subprotocol; `forward` runs both ways; a `read_stream` chunk crosses as a binary relay
frame; the serving connector without its `fb` line refuses the tunneled call
`unknown_agent` live, and with the line back it serves again. Last, the stub relay goes
silent without closing (#1329; it answers no Ping either): the call in flight ends with
the transport error once the leg's 45 s silence limit passes (the packaged program has no
shorter limit, so this part takes that long), both legs dial again by themselves and the
next call works.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id kernel_bridges
```
