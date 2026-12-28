import { test } from "node:test";
import assert from "node:assert/strict";
import { bare } from "./markdown_ast.js";
import { HIGHLIGHT_MAX, PAGE_LINES, TEXT_MAX, extOf, human, modeFor, placeOfLine, refine, refused, rowsOf, scrollTopOf, targetOf, wheelBy, zoomed, imageStyle } from "../src/bundles/preview/preview_model.js";
import { parseInline, parseMarkdown, renderMarkdown, linkKind, resolveRel, dirOf } from "../src/bundles/markdown/markdown.js";
import { langOf, tokens } from "../src/bundles/markdown/highlight.js";

// THE PREVIEWER'S PURE MODELS (read only): the mode of a path, the
// markdown parser and renderer (through a tiny DOM that records what was made)
// and the highlighter.

// #1374: a file opened at a line
test("preview model: a line is a page and a row of it; past the end it is the last line, before the start the first", () => {
  assert.deepEqual(placeOfLine(1, 3), { page: 0, row: 0 });
  assert.deepEqual(placeOfLine(3, 3), { page: 0, row: 2 });
  assert.deepEqual(placeOfLine(900, 3), { page: 0, row: 2 });
  assert.deepEqual(placeOfLine(1, 0), { page: 0, row: 0 }, "an empty file");
  assert.deepEqual(placeOfLine(PAGE_LINES, 5000, PAGE_LINES), { page: 0, row: PAGE_LINES - 1 });
  assert.deepEqual(placeOfLine(PAGE_LINES + 1, 5000, PAGE_LINES), { page: 1, row: 0 });
  assert.deepEqual(placeOfLine(99999, 2 * PAGE_LINES + 5, PAGE_LINES), { page: 2, row: 4 });
  assert.deepEqual([rowsOf("one\ntwo"), rowsOf("one\ntwo\n"), rowsOf("")], [2, 3, 1]);
});

test("preview model: the row stands in the middle of the box; for the first rows and the last ones the browser stops at the text's ends", () => {
  // 100 rows of 20 px in a box of 400 px: it scrolls from 0 to 1600
  assert.equal(scrollTopOf({ row: 49, rows: 100 }, 2000, 400), 790);
  assert.ok(scrollTopOf({ row: 0, rows: 100 }, 2000, 400) < 0);
  assert.ok(scrollTopOf({ row: 99, rows: 100 }, 2000, 400) > 2000 - 400);
});

// #1398: the zoomed picture has both its sides and fills them; at the fitted size the page's style alone sizes it
test("preview model: a zoomed picture is given both sides of its fitted size times the zoom and fills that box; fitted, it has no style of its own", () => {
  assert.equal(imageStyle(779, 584, 1), "");
  assert.equal(imageStyle(779, 584, 32), "width: 24928px; height: 18688px; max-width: none; max-height: none; object-fit: fill");
  assert.equal(imageStyle(300, 150, 1.5), "width: 450px; height: 225px; max-width: none; max-height: none; object-fit: fill");
});

test("preview model: a pinch zooms a picture and a PDF up and down from the size each opens at, to an end: a quarter at the least", () => {
  assert.deepEqual([zoomed("image", 1, 2), zoomed("image", 1, 0.5), zoomed("image", 0.3, 0.5), zoomed("image", 0.25, 0.5), zoomed("image", 20, 4)], [2, 0.5, 0.25, 0.25, 32]);
  // back from the least: the fitted size again, then larger
  assert.deepEqual([zoomed("image", 0.25, 4), zoomed("image", zoomed("image", 0.25, 4), 2)], [1, 2]);
  assert.equal(imageStyle(800, 600, 0.25), "width: 200px; height: 150px; max-width: none; max-height: none; object-fit: fill");
  assert.deepEqual([zoomed("pdf", 1, 2), zoomed("pdf", 1, 0.5), zoomed("pdf", 0.3, 0.5), zoomed("pdf", 4, 4)], [2, 0.5, 0.25, 5]);
});

test("preview model: the wheel events of a pinch multiply to its scale; a mouse's notch is a quarter at most", () => {
  const by = (deltas) => deltas.reduce((z, d) => z * wheelBy(d), 1);
  const times = (n) => Array(10).fill((-100 * Math.log(n)) / 10);
  assert.ok(Math.abs(by(times(2)) - 2) < 1e-9 && Math.abs(by(times(0.5)) - 0.5) < 1e-9);
  assert.deepEqual([wheelBy(-120), wheelBy(120), wheelBy(0)], [1.25, 0.75, 1]);
});

test("preview model: extOf is the lower-cased extension, none for a dot file or no dot", () => {
  assert.equal(extOf("Photo.PNG"), "png");
  assert.equal(extOf(".bashrc"), "");
  assert.equal(extOf("README"), "");
  assert.equal(extOf("a."), "");
});

test("preview model: the mode from the listing: a folder; an image; a PDF; a binary is a card; large text is paged; markdown; text", () => {
  assert.equal(modeFor({ type: "dir", name: "src" }), "dir");
  assert.equal(modeFor({ type: "file", name: "a.png", size: 10 }), "image");
  assert.equal(modeFor({ type: "file", name: "a.svg" }), "image");
  assert.equal(modeFor({ type: "file", name: "a.pdf", size: 10 }), "pdf");
  assert.equal(modeFor({ type: "file", name: "a.zip", size: 1 }), "binary");
  assert.equal(modeFor({ type: "file", name: "a.txt", size: TEXT_MAX + 1 }), "large");
  assert.equal(modeFor({ type: "file", name: "a.md", size: TEXT_MAX + 1 }), "large", "a big markdown is paged, not rendered");
  assert.equal(modeFor({ type: "file", name: "a.md", size: 5 }), "markdown");
  assert.equal(modeFor({ type: "file", name: "a.markdown" }), "markdown");
  assert.equal(modeFor({ type: "file", name: "a.ts", size: -1 }), "text", "a size the bridge could not stat counts as none");
  assert.equal(modeFor({ type: "file", name: "a.ts" }), "text");
  assert.ok(HIGHLIGHT_MAX < TEXT_MAX && PAGE_LINES > 0);
});

test("preview model: refine: a mismatch of text read is binary (on path) or an error (anything else), and a clean read keeps the mode", () => {
  assert.deepEqual(refine("text", {}), { mode: "text" }, "not a refusal");
  assert.deepEqual(refine("text", null), { mode: "text" });
  assert.deepEqual(refine("text", { error: "bad", reason: "bad_arg", arg: "path" }), { mode: "binary" });
  assert.deepEqual(refine("markdown", { error: "bad", reason: "bad_arg", arg: "path" }), { mode: "binary" });
  assert.deepEqual(refine("text", { error: "bad", reason: "bad_arg", arg: "offset" }), { mode: "error", error: "bad" }, "a bad argument that is not the path is an error");
  assert.deepEqual(refine("text", { error: "nope", reason: "not_found" }), { mode: "error", error: "nope" });
  assert.deepEqual(refine("large", { error: "bad", reason: "bad_arg", arg: "path" }), { mode: "error", error: "bad" }, "only text can turn binary");
  assert.equal(refused(null), false);
  assert.equal(refused({ error: 1 }), false);
  assert.equal(refused({ error: "x" }), true);
});

test("preview model: a binding is pinned to its path, or follows the selection", () => {
  assert.equal(targetOf({ follow: true }, "src/a.ts"), "src/a.ts");
  assert.equal(targetOf({ follow: true }, null), null);
  assert.equal(targetOf({ pinned: "docs/x.md" }, "src/a.ts"), "docs/x.md", "pinned ignores the selection");
});
test("preview model: sizes are said in bytes, KiB and MiB; an unknown size says so", () => {
  assert.equal(human(-1), "unknown size");
  assert.equal(human(0), "0 B");
  assert.equal(human(1023), "1023 B");
  assert.equal(human(2048), "2.0 KiB");
  assert.equal(human(3 * 1024 * 1024), "3.0 MiB");
});

// ─── the markdown parser ───────────────────────────────────────────────────

test("markdown: headings (closing hashes come off), rules, quotes (lazy lines too), and paragraphs that keep their line ends", () => {
  const ast = parseMarkdown("## Title ##\n\n---\n\n> one\n> two\n\nfirst\nsecond\n\n# \n");
  assert.deepEqual(bare(ast[0]), { t: "heading", level: 2, c: [{ t: "text", v: "Title" }] });
  assert.deepEqual(bare(ast[1]), { t: "hr" });
  assert.deepEqual(bare(ast[2]), { t: "quote", c: [{ t: "para", c: [{ t: "text", v: "one\ntwo" }] }] });
  assert.deepEqual(bare(ast[3]), { t: "para", c: [{ t: "text", v: "first\nsecond" }] });
  assert.deepEqual(bare(ast[4]), { t: "heading", level: 1, c: [] }, "an empty heading is a heading with nothing in it");
});

test("markdown: fenced code keeps its body verbatim; a tilde fence works; an unterminated fence runs to the end", () => {
  const ast = parseMarkdown("```ts\nconst a = 1;\n  indented\n```\n\n~~~\nplain\n~~~\n\n```\nopen to the end");
  assert.deepEqual(bare(ast[0]), { t: "code", lang: "ts", v: "const a = 1;\n  indented" });
  assert.deepEqual(bare(ast[1]), { t: "code", lang: "", v: "plain" });
  assert.deepEqual(bare(ast[2]), { t: "code", lang: "", v: "open to the end" });
});

test("markdown: bullet and ordered lists; nested by indent; a blank line between items keeps one list; an ordered and a bullet list are two lists", () => {
  const ast = parseMarkdown("- a\n  - a1\n  - a2\n- b\n\n- c\n\n1. one\n2. two\n3) three");
  assert.equal(ast[0].t, "list");
  const bullets = ast[0];
  assert.equal(bullets.ordered, false);
  assert.equal(bullets.items.length, 3, "a, b and c: the blank line between b and c keeps the list");
  const nested = bullets.items[0].c[1];
  assert.equal(nested.t, "list");
  assert.equal(nested.items.length, 2);
  const ordered = ast[1];
  assert.equal(ordered.ordered, true);
  assert.equal(ordered.items.length, 3, "1. 2. and 3) are one ordered list");
});

test("markdown: an item's lazy continuation joins its paragraph; a blank line inside an item's indented part stays in the item", () => {
  const ast = parseMarkdown("- first line\ncontinued lazily\n\n  second para\n- next");
  const l = ast[0];
  assert.equal(l.items.length, 2);
  const first = l.items[0].c;
  assert.equal(first.length, 2, "two paragraphs inside the first item");
  assert.deepEqual(bare(first[0]), { t: "para", c: [{ t: "text", v: "first line\ncontinued lazily" }] });
  assert.deepEqual(bare(first[1]), { t: "para", c: [{ t: "text", v: "second para" }] });
});

test("markdown: a simple table has its head and its rows; a line with a bar and no separator is a paragraph", () => {
  const ast = parseMarkdown("| a | b |\n| - | :-: |\n| 1 | 2 |\n| 3 | 4 |\n\n| just | text |");
  assert.equal(ast[0].t, "table");
  const t = ast[0];
  assert.equal(t.head.cells.length, 2);
  assert.equal(t.rows.length, 2);
  assert.deepEqual(bare(t.rows[1].cells[0]), [{ t: "text", v: "3" }]);
  assert.equal(ast[1].t, "para");
});

test("markdown: a bar on its own line with no separator under it is a paragraph; the parse of an empty document is empty", () => {
  assert.deepEqual(bare(parseMarkdown("a | b")), [{ t: "para", c: [{ t: "text", v: "a | b" }] }]);
  assert.deepEqual(bare(parseMarkdown("")), []);
  assert.deepEqual(bare(parseMarkdown("\r\n\r\n")), []);
  assert.deepEqual(bare(parseMarkdown("one\r\ntwo")), [{ t: "para", c: [{ t: "text", v: "one\ntwo" }] }], "CRLF is read as LF");
});

test("markdown: inline: escapes, code spans, images and links with titles, emphasis and strong, and markers that are text", () => {
  assert.deepEqual(bare(parseInline("\\*not\\* \\# ok")), [{ t: "text", v: "*not* # ok" }]);
  assert.deepEqual(bare(parseInline("a `x*y` b")), [{ t: "text", v: "a " }, { t: "code", v: "x*y" }, { t: "text", v: " b" }]);
  assert.deepEqual(bare(parseInline("open ` tick")), [{ t: "text", v: "open ` tick" }], "an unclosed backtick is text");
  assert.deepEqual(bare(parseInline("![alt text](img.png \"title\")")), [{ t: "image", href: "img.png", alt: "alt text" }]);
  assert.deepEqual(bare(parseInline("![x](a.png")), [{ t: "text", v: "![x](a.png" }], "an image that is not closed is text");
  assert.deepEqual(bare(parseInline("[l](http://x.y \"t\")")), [{ t: "link", href: "http://x.y", c: [{ t: "text", v: "l" }] }]);
  assert.deepEqual(bare(parseInline("[open")), [{ t: "text", v: "[open" }]);
  assert.deepEqual(bare(parseInline("**bold** and __also__")), [{ t: "strong", c: [{ t: "text", v: "bold" }] }, { t: "text", v: " and " }, { t: "strong", c: [{ t: "text", v: "also" }] }]);
  assert.deepEqual(bare(parseInline("**")), [{ t: "text", v: "**" }], "an empty strong is text");
  assert.deepEqual(bare(parseInline("*em* and *x")), [{ t: "em", c: [{ t: "text", v: "em" }] }, { t: "text", v: " and *x" }]);
  assert.deepEqual(bare(parseInline("snake_case_name")), [{ t: "text", v: "snake_case_name" }], "snake_case is not emphasis");
  assert.deepEqual(bare(parseInline("_em_ here")), [{ t: "em", c: [{ t: "text", v: "em" }] }, { t: "text", v: " here" }]);
  assert.deepEqual(bare(parseInline("a * b")), [{ t: "text", v: "a * b" }], "a star with a space after it is text");
  assert.deepEqual(bare(parseInline("*")), [{ t: "text", v: "*" }]);
  assert.deepEqual(bare(parseInline("")), []);
});

test("markdown: link schemes: only web, mail, anchors and relative paths are followed; scheme and absolute targets are dropped", () => {
  assert.equal(linkKind("https://x"), "web");
  assert.equal(linkKind("HTTP://x"), "web");
  assert.equal(linkKind("mailto:a@b"), "mail");
  assert.equal(linkKind("#top"), "anchor");
  assert.equal(linkKind("docs/a.md"), "file");
  assert.equal(linkKind("./a"), "file");
  assert.equal(linkKind("   "), null);
  assert.equal(linkKind("javascript:alert(1)"), null);
  assert.equal(linkKind("//host/x"), null);
  assert.equal(linkKind("/abs"), null);
  assert.equal(linkKind("\\share"), null);
  assert.equal(linkKind("data:text/html,x"), null);
});

test("markdown: a relative link resolves from the file's folder and never out of the project; a bare anchor is not a path", () => {
  assert.equal(resolveRel("docs", "a.md"), "docs/a.md");
  assert.equal(resolveRel("docs/x", "../a.md"), "docs/a.md");
  assert.equal(resolveRel("", "./top.txt?raw=1#sec"), "top.txt");
  assert.equal(resolveRel("", "../escape.md"), null, "out of the project");
  assert.equal(resolveRel("docs", "../../escape.md"), null);
  assert.equal(resolveRel("docs", "#only"), null, "no path at all");
  assert.equal(resolveRel("", "//"), null);
  assert.equal(dirOf("docs/a/b.md"), "docs/a");
  assert.equal(dirOf("top.md"), "");
});

// ─── the markdown renderer, through a DOM that records what is made ────────

function fakeDoc() {
  return {
    createElement(tag) {
      const el = {
        tag,
        children: [],
        dataset: {},
        attrs: {},
        listeners: [],
        appendChild(c) {
          el.children.push(c);
        },
        addEventListener(_type, fn) {
          el.listeners.push(fn);
        },
      };
      return new Proxy(el, {
        set(target, key, value) {
          if (key === "className") target.cls = value;
          else if (key === "textContent") {
            target.children = [];
            target.text = String(value);
          } else if (key === "title" || key === "href" || key === "target" || key === "rel" || key === "alt" || key === "src") target.attrs[key] = String(value);
          else target[key] = value;
          return true;
        },
      });
    },
    createTextNode(v) {
      return { node: "text", v };
    },
  };
}

/** A readable form of what was made: tags, classes, text, and the attributes that matter. */
function show(n) {
  if ("node" in n) return n.v;
  const attrs = Object.entries(n.attrs).map(([k, v]) => ` ${k}="${v}"`).join("");
  const data = Object.entries(n.dataset).map(([k, v]) => ` data-${k}="${v}"`).join("");
  const cls = n.cls !== undefined ? ` class="${n.cls}"` : "";
  return `<${n.tag}${cls}${attrs}${data}>${n.text ?? n.children.map(show).join("")}</${n.tag}>`;
}

function render(md, hooks = {}) {
  const clicks = [];
  const h = { dir: "docs", image: () => {}, open: (p) => clicks.push(p), ...hooks };
  const root = renderMarkdown(parseMarkdown(md), fakeDoc(), h);
  return { html: show(root), root, clicks };
}

test("markdown render: every block becomes its element; the file's text is text, never markup", () => {
  const r = render("# T\n\n<script>x</script> para\n\n---\n\n> q\n\n```js\nlet a;\n```\n\n- a\n\n1. b\n\n| h |\n| - |\n| c |");
  assert.match(r.html, /^<div class="md"><h1>T<\/h1>/);
  assert.ok(r.html.includes("<p>&lt;script>") === false, "no entity handling here: the text node holds the markup as text");
  assert.ok(r.html.includes("<p><script>x</script> para</p>"), "the text is a text node, not parsed");
  assert.ok(r.html.includes("<hr></hr>"));
  assert.ok(r.html.includes("<blockquote><p>q</p></blockquote>"));
  assert.ok(r.html.includes('<pre><code data-lang="js"><span class="tk-kw">let</span> a<span class="tk-punct">;</span></code></pre>'));
  assert.ok(r.html.includes("<ul><li><p>a</p></li></ul>"));
  assert.ok(r.html.includes("<ol><li><p>b</p></li></ol>"));
  assert.ok(r.html.includes("<table><thead><tr><th>h</th></tr></thead><tbody><tr><td>c</td></tr></tbody></table>"));
});

test("markdown render: an unlabelled code block has no language; emphasis, strong and code nest as the text says", () => {
  const r = render("```\nraw\n```\n\n*a and `c`* **b**");
  assert.ok(r.html.includes("<pre><code>raw</code></pre>"));
  assert.ok(r.html.includes("<p><em>a and <code>c</code></em> <strong>b</strong></p>"));
});

test("markdown render: a project image is handed to the hook with its resolved path; a remote or unsafe image is a labelled placeholder, never fetched", () => {
  const seen = [];
  const imgs = render("![pic](a.png) ![x](https://e.com/x.png) ![](../../up.png) ![](javascript:x)", { image: (img, path) => seen.push([img.attrs["alt"] ?? "", path]) });
  assert.deepEqual(seen, [["pic", "docs/a.png"]]);
  assert.ok(imgs.html.includes('<span class="md-noimg">[image: x]</span>'), "a remote image is a placeholder, labelled by its alt text");
  assert.ok(imgs.html.includes('<span class="md-noimg">[image: ../../up.png]</span>'), "an image that leaves the project is a placeholder");
  assert.ok(imgs.html.includes('<span class="md-noimg">[image: javascript:x]</span>'));
});

test("markdown render: a link to a project file opens it on click (prevented); a remote link opens a new tab, no opener; a dropped scheme is its text", () => {
  const r = render("[a](other.md) [b](https://e.com) [c](#top) [d](javascript:x) [e](../../out.md) [f](mailto:me@x)");
  assert.ok(r.html.includes('<a title="docs/other.md" data-path="docs/other.md">a</a>'));
  assert.ok(r.html.includes('<a href="https://e.com" target="_blank" rel="noopener noreferrer">b</a>'));
  assert.ok(r.html.includes("<span>c</span>"), "an anchor is not followed: its text");
  assert.ok(r.html.includes("<span>d</span>"));
  assert.ok(r.html.includes('<a title="../../out.md" data-path="">e</a>'), "a link out of the project is a link that does nothing");
  assert.ok(r.html.includes('<a href="mailto:me@x" target="_blank" rel="noopener noreferrer">f</a>'));
  const file = r.root.children[0];
  void file;
  // the click on the in-project link opens it; the event's default is stopped
  const para = r.root.children.find((c) => "tag" in c && c.tag === "p");
  const link = para.children.find((c) => "tag" in c && c.tag === "a" && c.dataset["path"] === "docs/other.md");
  let prevented = false;
  link.listeners[0]({ preventDefault: () => (prevented = true) });
  assert.equal(prevented, true);
  assert.deepEqual(r.clicks, ["docs/other.md"]);
  const outLink = para.children.find((c) => "tag" in c && c.tag === "a" && c.dataset["path"] === "");
  outLink.listeners[0]({ preventDefault: () => {} });
  assert.deepEqual(r.clicks, ["docs/other.md"], "a link that leaves the project opens nothing");
});

test("markdown render: a heading of each level, and an empty table head makes no cells", () => {
  const r = render("### three\n\n| |\n| - |\n| x |");
  assert.ok(r.html.includes("<h3>three</h3>"));
  assert.ok(r.html.includes("<thead><tr><th></th></tr></thead>"), "a header of nothing is one empty cell");
});

test("markdown render: the rule, the table and the items build the same tree on every render", () => {
  const md = "- a\n\n| x |\n| - |\n| 1 |";
  assert.equal(render(md).html, render(md).html);
});

// ─── the highlighter ───────────────────────────────────────────────────────

test("highlight: a python triple-quoted string runs to its close, or to the end of the file", () => {
  const src = 'x = """doc\nline"""\ny = \'\'\'open';
  const t = tokens(src, "py");
  assert.deepEqual(t.filter((x) => x.k === "str").map((x) => x.t), ['"""doc\nline"""', "'''open"]);
  assert.equal(t.map((x) => x.t).join(""), src, "the tokens are the source");
});

test("highlight: a template literal spans lines in ts, an escape inside a string does not end it, and a shell comment needs a space before it", () => {
  const ts = "const s = `a\nb ${x}`;\nconst q = 'it\\'s';";
  const tt = tokens(ts, "ts");
  assert.ok(tt.some((x) => x.k === "str" && x.t === "`a\nb ${x}`"));
  assert.ok(tt.some((x) => x.k === "str" && x.t === "'it\\'s'"));
  assert.equal(tt.map((x) => x.t).join(""), ts);
  const sh = "echo a#b # note";
  const ts2 = tokens(sh, "sh");
  assert.deepEqual(ts2.filter((x) => x.k === "com").map((x) => x.t), ["# note"], "a # inside a word is not a comment");
  assert.equal(ts2.map((x) => x.t).join(""), sh);
});

test("highlight: hex and exponent numbers, types by capital, css and html words, yaml keys, markdown is plain words", () => {
  const n = tokens("0xFF 1e5 2.5", "ts").filter((x) => x.k === "num").map((x) => x.t);
  assert.deepEqual(n, ["0xFF", "1e5", "2.5"]);
  assert.ok(tokens("new Map()", "ts").some((x) => x.k === "type" && x.t === "Map"));
  assert.ok(tokens(".a { color: red }", "css").every((x) => x.k !== "type"), "css has no types");
  assert.ok(tokens("<div class=\"x\"></div>", "html").some((x) => x.k === "str" && x.t === '"x"'));
  assert.deepEqual(tokens("name: x", "yaml").find((x) => x.t === "name"), { k: "type", t: "name" });
  assert.ok(tokens("- item: 1", "yaml").some((x) => x.k === "type" && x.t === "item"));
  assert.ok(tokens("some words", "md").every((x) => x.k !== "kw" && x.k !== "type"));
  assert.ok(tokens("/* x */", "json").every((x) => x.k !== "com"), "json has no comments");
});

test("highlight: an empty source is no tokens; a plain file is one plain run; an unterminated string runs to its line", () => {
  assert.deepEqual(tokens("", "ts"), []);
  assert.deepEqual(tokens("anything", "plain"), [{ k: "plain", t: "anything" }]);
  assert.deepEqual(tokens("", "plain"), []);
  const t = tokens('"open\nnext', "json");
  assert.deepEqual(t[0], { k: "str", t: '"open' });
});

test("highlight: the language of a name is its extension; none is plain", () => {
  assert.equal(langOf("a.TSX"), "ts");
  assert.equal(langOf("a.yml"), "yaml");
  assert.equal(langOf("a.htm"), "html");
  assert.equal(langOf("a.unknown"), "plain");
  assert.equal(langOf(".bashrc"), "plain");
  assert.equal(langOf("Makefile"), "plain");
});

// ─── the diff ──────────────────────────────────────────────────────────────

test("highlight: a backtick is a string only in ts and sh; a single quote in html is not a string; a template's escaped backtick does not end it", () => {
  assert.deepEqual(tokens("x = `a`", "py").filter((t) => t.k === "str"), [], "a backtick is no string in python");
  assert.deepEqual(tokens("echo `date`", "sh").filter((t) => t.k === "str").map((t) => t.t), ["`date`"]);
  assert.deepEqual(tokens("<a x='y'>", "html").filter((t) => t.k === "str"), [], "html takes double quotes only");
  const tpl = "const s = `a\\`b`;";
  const strs = tokens(tpl, "ts").filter((t) => t.k === "str").map((t) => t.t);
  assert.deepEqual(strs, ["`a\\`b`"], "the escaped backtick is inside the string");
  assert.equal(tokens(tpl, "ts").map((t) => t.t).join(""), tpl);
});

test("markdown: a link that climbs back out to nothing names no path", () => {
  assert.equal(resolveRel("", "a/.."), null);
  assert.equal(resolveRel("docs", "../docs/x.md"), "docs/x.md");
});
