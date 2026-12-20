# E87 `skins` — the one skin per backdrop and the skin agent

Phase 4 (#49): every colour, radius, font family, shadow and motion value of
the canvas comes from the SKIN (W3C design tokens, compiled in the page), fixed
by the backdrop: `dark` on the web, `glass` in the app's window, unless the skin
agent's record picks one (#845: the blueprint's `skin`, its stock skins its own).
Seeded: one py_agent panel and one terminal (an exec agent, as E65 seeds one), and a
full-screen shader background (`plasma-waves`) picked on the background agent (`update_agent`).

PLAIN TAB (backdrop web):

1. `<html data-skin="dark" data-backdrop="web">`;
2. dark's computed styles are the dark tokens': the body `rgb(6, 6, 12)`, a cell's
   bezel (`::before`) `rgba(15, 15, 25, 0.88)`, `--fc-color-accent-base` is
   `rgb(183 140 255)`, `#bg[data-background]` is `drawn`, the terminal's fg `#e5e5e5`;
3. the skin agent's reflect lists its stock skins (`day`, `dark`, `glass`, `ember`); `skin`,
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
