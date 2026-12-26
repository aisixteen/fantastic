# Vendored dependencies — hermetic, security-assessed

**No CDN, no npm at runtime.** KaTeX comes from its project's own release page on
GitHub (see below). Every other byte here was pulled from the canonical
npm registry tarball, which was verified against the registry's signed
`dist.integrity` (sha512) before extraction. `three` was additionally
cross-checked byte-identical across jsdelivr + unpkg + jsdelivr's published SRI.
All MIT-licensed. Re-verify any file with `shasum -a 256 <file>` against the
table below; re-pull with the npm tarball + integrity check (see scripts/ or
this file's git history).

| file | package@version | from tarball | bytes | sha256 | tarball integrity (npm-signed) | license |
|---|---|---|---|---|---|---|
| `three.module.js` | three@0.160.0 | `build/three.module.js` | 1272972 | `76dea8151bc9352aef3528b4262e249b2604f62543828328db978d060d61a495` | `sha512-DLU8lc0zNIPkM7rH5/e1Ks1Z8tWCGRq6g8mPowdDJpw1CFBJMU7UoJjC6PefXW7z//SSl0b2+GCw14LB+uDhng==` | MIT |
| `xterm.js` | @xterm/xterm@6.0.0 **+ one in-place edit** (see below) | `lib/xterm.js` | 488760 | `0ad2489b7e22e5c7bc91dc5c8db57a89f105b9ec6350eebd23468adacd4be9f4` (the tarball's: `14903579ff54664cd72f8e8699e6961a6272c21863ec1c3b118cdc8af5d4a972`) | `sha512-TQwDdQGtwwDt+2cgKDLn0IRaSxYu1tSUjgKarSDkUM0ZNiSRXFpjxEsvc/Zgc5kq5omJ+V0a8/kIM2WD3sMOYg==` | MIT |
| `xterm.css` | @xterm/xterm@6.0.0 | `css/xterm.css` | 7112 | `854a7c0fb70e8b1a083c16797ab827299fb18744f5ad34f227b48337e33293c6` | `sha512-TQwDdQGtwwDt+2cgKDLn0IRaSxYu1tSUjgKarSDkUM0ZNiSRXFpjxEsvc/Zgc5kq5omJ+V0a8/kIM2WD3sMOYg==` | MIT |
| `addon-webgl.js` | @xterm/addon-webgl@0.19.0 **+ fantastic.patch** (REBUILT, see below) | xterm.js tag 6.0.0 `addons/addon-webgl/src` | 127964 | `578070a6268da635af84d58586cd5398aaa992725cbfb43bcc7086001195d9bd` | `sha512-b3fMOsyLVuCeNJWxolACEUE…` (0.19.0 tarball; its `src/` = the tag's) | MIT |
| `addon-fit.js` | @xterm/addon-fit@0.11.0 | `lib/addon-fit.js` | 1521 | `ba3ea256ce0620a0992a197d6c9baea64823fc93d8da07a9e366ca9943c18527` | `sha512-jYcgT6xtVYhnhgxh3QgYDnnNMYTcf8ElbxxFzX0IZo+vabQqSPAjC3c1wJrKB5E19VwQei89QCiZZP86DCPF7g==` | MIT |
| `signals-core.js` | @preact/signals-core@1.15.0 | `dist/signals-core.mjs` | 6628 | `3aa112f61e73e4374105f40333b7f6206c7d40d1040d4df1b6e5b71ae1469475` | `sha512-iYhZ8rLdxFjzrBhQol4fKeSgYUJzjVEqeYeIJdT6EbcFSOpbMtA6org/SdJ2mBxVqvRJVdRD67SH+kKGpNTlMg==` | MIT (Copyright (c) 2022-present Preact Team) |
| `katex.mjs` | KaTeX@0.19.1 | `katex/katex.mjs` | 603305 | `5f0c3749f8b28ce1a63b68de34d3950bb4aa1a9e0130865e4b09ecc9a250c8b7` | `sha256-751e29ffb0c5bc184f08692a0aa905ff86a59ced07f635a27e72a7b7bc53036c` (the release's `katex.tar.gz`, not npm) | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `katex.min.css` | KaTeX@0.19.1 | `katex/katex.min.css` | 24793 | `00e0b094171b07f58422075f469b4feac2b2f7bce1aeec943c08da4d697f4dcf` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_AMS-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_AMS-Regular.woff2` | 28076 | `0cdd387c9590a1a9f9794560022dbb59654a7d86f187aa0c81495ad42d3a7308` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Caligraphic-Bold.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Caligraphic-Bold.woff2` | 6912 | `de7701e42cf1f4cf0b766c03fb27977207eee2f4fd5d76fa82188406da43ea4c` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Caligraphic-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Caligraphic-Regular.woff2` | 6908 | `5d53e70ad607c2352162dec9e0923fb54ecdafaccbf604cd8dcf7d00facb989b` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Fraktur-Bold.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Fraktur-Bold.woff2` | 11348 | `74444efd593c005e3f4573b44524704c0af0a937fe911cca9e94068d0d140d3f` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Fraktur-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Fraktur-Regular.woff2` | 11316 | `51814d270d06ff0255dba0799994fa4d8c84d11f09951d47595f4abb1f3602dc` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Main-Bold.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Main-Bold.woff2` | 25324 | `0f60d1b897938ec918c8ce073092411baf9438f6739465693ff18b0f9d20b021` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Main-BoldItalic.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Main-BoldItalic.woff2` | 16780 | `99cd42a3c072d918f2f44984a807cf7aa16e13545fd0875fc07c6c65f99e715b` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Main-Italic.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Main-Italic.woff2` | 16988 | `97479ca6cce906abc961ecac96faa5f9ca2e61b8e7670d475826bcdee9a7c267` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Main-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Main-Regular.woff2` | 26272 | `c2342cd8b869e01752a9321dc17213fc40d4d04c79688c1d43f2cf316abd7866` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Math-BoldItalic.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Math-BoldItalic.woff2` | 16400 | `dc47344dbb6cb5b655c8460d561f4df5f501b90c804ad3c6cec65fe322351ab1` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Math-Italic.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Math-Italic.woff2` | 16440 | `7af58c5ec8f132a2ddde9027c6d7814decce4d3b822a11192a42a20e2e973264` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_SansSerif-Bold.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_SansSerif-Bold.woff2` | 12216 | `e99ae51144bf1232efcc1bfe5add36262c6866b0faab24fa75740e1b98577a62` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_SansSerif-Italic.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_SansSerif-Italic.woff2` | 12028 | `00b26ac825e2095056396e0553b8ac26d3f8ad158c3826e28b4c45b385c4714a` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_SansSerif-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_SansSerif-Regular.woff2` | 10344 | `68e8c73ef42afd3ccec58bf0fba302cce448938e7fc020a5e31f8a952eee1342` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Script-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Script-Regular.woff2` | 9644 | `036d4e95149b69ff9bcc0cd55771efeb25ffa3947293e69acd78d5ac328c684b` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Size1-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Size1-Regular.woff2` | 5468 | `6b47c40166b6dbe21a5dfca7718413f2147fd2399be1ba605d8ad39cedf25dfe` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Size2-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Size2-Regular.woff2` | 5208 | `d04c54219f9eaec6d4d4fd42dfb28785975a4794d6b2fc71e566b9cd6db842dd` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Size3-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Size3-Regular.woff2` | 3624 | `73d591271b1604960cb10bb90fee021670af7297017e0e98480b332d11f51995` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Size4-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Size4-Regular.woff2` | 4928 | `a4af7d414440a1c1790825cfb700cf9cf43b0f2c4b04f0ebc523011ad9853ec0` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |
| `fonts/KaTeX_Typewriter-Regular.woff2` | KaTeX@0.19.1 | `katex/fonts/KaTeX_Typewriter-Regular.woff2` | 13568 | `71d517d67827787cfabdf186914cc3358eda539e37931941f2b2fd4a21f68c0b` | as `katex.mjs` | MIT (Copyright (c) 2013-2020 Khan Academy and other contributors) |

## Roles

- `three.module.js` — ESM — import * as THREE
- `xterm.js` — UMD — sets window.Terminal
- `xterm.css` — stylesheet
- `addon-fit.js` — UMD — sets window.FitAddon
- `signals-core.js` — ESM — `signal`, `computed`, `effect`, `batch`, `untracked`: the view-models' state (MVVM, #1100); byte-identical to the tarball's `dist/signals-core.mjs`
- `katex.mjs` — ESM — `katex`: draws the formulas of a Markdown text (`bundles/markdown/math.js`, #1353); byte-identical to the release's
- `katex.min.css` — its stylesheet; `index.html` links it, a shadow root takes its rules as text (`bundles/vendor_css.js`); byte-identical to the release's
- `fonts/*.woff2` — the 20 fonts it names first; its `woff` and `ttf` copies of them are left out (every browser the page runs in reads `woff2`)
- `addon-webgl.js` — ESM — `WebglAddon`: the terminals' renderer, through ONE shared WebGL context (patched)

## Provenance

- three@0.160.0: `https://registry.npmjs.org/three/-/three-0.160.0.tgz`
- @xterm/xterm@6.0.0: `https://registry.npmjs.org/@xterm/xterm/-/xterm-6.0.0.tgz`
- @xterm/addon-fit@0.11.0: `https://registry.npmjs.org/@xterm/addon-fit/-/addon-fit-0.11.0.tgz`
- @preact/signals-core@1.15.0: `https://registry.npmjs.org/@preact/signals-core/-/signals-core-1.15.0.tgz`
- KaTeX@0.19.1: `https://github.com/KaTeX/KaTeX/releases/download/v0.19.1/katex.tar.gz` (the project's release page, 2026-12-26)
- @xterm/xterm@6.0.0 `lib/xterm.js`, ONE edit in `getCoordsRelativeToElement` (module 5251):
  the offset from the element's box is divided by the element's on-screen scale
  (`getBoundingClientRect().width / offsetWidth`, same for height) before the padding is
  taken off. The canvas zooms its world with a CSS `scale()`, and the stock code divided a
  scaled offset by the unscaled cell size, so a click at any zoom but 1 hit the wrong row
  and column. Replaced `return[t.clientX-s.left-n,t.clientY-s.top-o]}` with
  `const z=i.offsetWidth?s.width/i.offsetWidth:1,w=i.offsetHeight?s.height/i.offsetHeight:1;return[(t.clientX-s.left)/z-n,(t.clientY-s.top)/w-o]}`.
- @xterm/addon-webgl@0.19.0 — NOT the tarball's bundle: rebuilt from xterm.js tag 6.0.0
  (`f447274f`, whose `addons/addon-webgl/src` is the 0.19.0 tarball's `src/`) with
  `../../vendor-src/addon-webgl/fantastic.patch`, by `vendor-src/addon-webgl/build.sh`
  (an esbuild named by `ESBUILD`). The patch (owner 2026-10-09, the E65 load test):
  ONE shared WebGL2 context for every terminal, each copying its frame into its own 2D
  canvas (a page keeps only ~16 WebGL contexts); the atlas page-layout VERSION every
  sharing renderer compares (xterm.js master #6055 — a cleared/merged shared atlas left
  sibling terminals drawing stale glyphs; 6.0.0's one-owner flag never reset).
  Atlas page textures sample NEAREST, no mipmaps (owner 2026-10-12, E66): glyphs are
  drawn 1:1, and LINEAR made a glyph re-rasterized at another atlas spot draw
  slightly different edges.
  A page merge while a frame places new glyphs rebuilds the whole model in that
  same frame (E66: rows already drawn kept stale texture coords until the next draw).
