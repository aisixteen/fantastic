# E87 `skins` — the one skin per backdrop and the skin agent

Phase 4 (#49): every colour, radius, font family, shadow and motion value of
the canvas comes from the SKIN (W3C design tokens, compiled in the page), fixed
by the backdrop: `dark` on the web, `glass` in the app's window, unless the skin
agent's record picks one (#845: the blueprint's `skin`, its stock skins its own).
Seeded: one py_agent panel and one terminal (an exec agent, as E65 seeds one), and a
full-screen shader background (`plasma-waves`) picked on the background agent (`update_agent`).

PLAIN TAB (backdrop web):

1. `<html data-skin="dark" data-backdrop="web">`;
2. dark's computed styles are the dark tokens': the body `rgb(18, 7, 38)`, a cell's
   plate (`::before`) from `rgb(61, 36, 112)` to `rgb(42, 21, 78)`, `--fc-color-accent-base` is
   `rgb(180 140 255)`, `#bg[data-background]` is `drawn`, the terminal's fg `#f0e9ff`;
3. the skin agent's reflect lists its stock skins (`day`, `night`, `dark`, `glass`, `ember`); `skin`,
   `list`, `use`, `add` and `delete` are no verbs of the canvas (refused); the page
   still shows dark;
4. the skin agent's record picks no skin (`skin: null`);
5. the backgrounds panel has the one heading, "Backgrounds": no Skins section,
   no skin rows.

SHELL-EMULATED TAB (backdrop native): `Page.addScriptToEvaluateOnNewDocument`
sets `window.__FANTASTIC_SHELL__ = Object.freeze({name: "probe", os: "macos",
webview: "wkwebview", backdrop: "native"})`, then the page opens again.

6. `data-skin` glass, `data-backdrop` native; the body is `rgba(0, 0, 0, 0)`;
   the bezel's alpha is below 0.6; `#bg[data-background]` is `none` while the
   background agent's record still names `plasma-waves`; the terminal's
   xterm theme foreground is `#ececec`.

THE GROUP (#925): this folder hosts the backdrop group; `test.yaml` lists its cases under
`cases:`, all on one launch (a debug CLI for the page hook, init, no seeded cell), each its own
pass or fail, every check named `<case>: <its old name>`:

| case | what | its body |
|---|---|---|
| E87 | the checks above on the free canvas | `probe.rs` |
| E87_fit | the same in the page's own default view, fit (#905) | `probe.rs` |
| E73 | a cell's chrome, corners, hover cost and head controls | `../E73_cell_chrome/case.rs` |
| E71 | Esc from a full view: the background, then the cells | `../E71_full_return/case.rs` |

E87 runs first: check 4 wants the skin agent's record to pick none, and no case sets it. Each case
makes its cells by the page's `create`; between cases the reset deletes every cell the last one
left, puts the skin's and the background's picks back, and each page closes with its
localStorage cleared.
