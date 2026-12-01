# E127 `export_cell_menu` — the cell menu's "Export…" writes a blueprint folder (#268)

A real host and a real page. The seeded team (`lead` > `mid` > `leaf`) sits under the
canvas: `lead`'s frame (id `lead`) shows it; a second frame (`cell_e127_page`) is a
py_agent panel. Export is the canvas's own `web_call export`, sent on as `user
export_subtree`. Open point: the thin client has no cell without a host agent (every
frame is an agent), so c) is kept as written until the owner rules on it. The page's `prompt` is replaced (a native dialog is not CDP
friendly) and answers `out/menu`.

a) a right-click (a CDP mouse event, button right) on the cell's head opens the
   menu: an "Export…" item is among its buttons;
b) a click on it asks the host `user export_subtree` (the host's own stream shows
   the call), the page toasts "exported 3 agents to out/menu", and `out/menu`
   holds the blueprint: nested, ports, no key / runtime field / row text;
c) the page-only cell's menu "Export…" toasts "has no host agent", asks the host
   nothing more and writes no folder;
d) a prompt answered with nothing writes nothing; no page error is logged.

Run: `cargo run --manifest-path e2e/Cargo.toml --locked -- --id export_cell_menu` (scripted, free).
