import { tint, tok } from "../skin/css.js";
import { vendorCss } from "../vendor_css.js";

// THE STYLE OF A DRAWN MARKDOWN TEXT (`.md`, `markdown.js`), the same in a chat's message and in
// the previewer: colours, fonts and radii through the skin's tokens, sizes from the text around it.
// The colours of highlighted code serve the previewer's source too (`.pv-code`).

const CSS = `
.md > :first-child { margin-top: 0; }
.md > :last-child { margin-bottom: 0; }
.md p, .md ul, .md ol, .md pre, .md blockquote, .md .md-scroll, .md .md-block { margin: 0 0 0.7em; }
.md h1, .md h2, .md h3, .md h4, .md h5, .md h6 { margin: 1em 0 0.4em; color: ${tok("color.text.bright")}; font-weight: 600; line-height: 1.3; }
.md h1 { font-size: 1.45em; }
.md h2 { font-size: 1.25em; }
.md h3 { font-size: 1.1em; }
.md h4, .md h5, .md h6 { font-size: 1em; }
.md strong { font-weight: 650; }
.md a { color: ${tok("color.accent.soft")}; cursor: pointer; text-decoration: underline; }
.md code { font: 0.86em ${tok("font.family.mono")}; padding: 1px 5px; border-radius: ${tok("radius.chip")}; background: ${tok("color.surface.code")}; }
.md pre { max-width: 100%; padding: 8px 10px; overflow-x: auto; scrollbar-width: thin; border-radius: ${tok("radius.card")}; background: ${tok("color.surface.code")}; color: ${tok("color.text.code")}; line-height: 1.45; }
.md pre code { padding: 0; background: none; white-space: pre; overflow-wrap: normal; }
.md blockquote { padding-left: 12px; border-left: 3px solid ${tok("color.line.strong")}; color: ${tok("color.text.muted")}; }
.md blockquote > :last-child, .md li > :last-child { margin-bottom: 0; }
.md hr { margin: 1em 0; border: 0; border-top: 1px solid ${tok("color.line.strong")}; }
.md ul, .md ol { padding-left: 1.7em; }
.md li { margin: 0.2em 0; }
.md li > p { margin-bottom: 0.3em; }
.md li > ul, .md li > ol { margin-bottom: 0; }
.md li.md-task { list-style: none; }
.md li.md-task > input { float: left; width: 13px; height: 13px; margin: 0.25em 0 0 -1.5em; }
.md .md-scroll { max-width: 100%; padding-bottom: 2px; overflow-x: auto; scrollbar-width: thin; }
.md table { border-collapse: collapse; }
.md th, .md td { border: 1px solid ${tok("color.line.button")}; padding: 3px 8px; text-align: left; vertical-align: top; overflow-wrap: normal; }
.md th { background: ${tint("color.accent.base", 10)}; font-weight: 600; }
.md [data-align=center] { text-align: center; }
.md [data-align=right] { text-align: right; }
.md img { max-width: 100%; }
.md .md-math { white-space: normal; overflow-wrap: normal; }
.md .md-block { display: block; max-width: 100%; padding: 2px 0; overflow-x: auto; overflow-y: hidden; scrollbar-width: thin; }
.md .md-block .katex-display { margin: 0.2em 0; }
.md .md-wrong { white-space: pre-wrap; overflow-wrap: anywhere; font: 0.86em ${tok("font.family.mono")}; color: ${tok("color.text.muted")}; }
:is(.md, .pv-code) .tk-kw { color: ${tok("color.syntax.keyword")}; }
:is(.md, .pv-code) .tk-str { color: ${tok("color.syntax.string")}; }
:is(.md, .pv-code) .tk-com { color: ${tok("color.syntax.comment")}; }
:is(.md, .pv-code) .tk-num { color: ${tok("color.syntax.number")}; }
:is(.md, .pv-code) .tk-type { color: ${tok("color.syntax.type")}; }
:is(.md, .pv-code) .tk-punct { color: ${tok("color.syntax.punct")}; }
`;

/** The style for the root a text is drawn in: KaTeX's rules and the ones above. */
export const markdownCss = () => `${vendorCss("katex")}\n${CSS}`;
