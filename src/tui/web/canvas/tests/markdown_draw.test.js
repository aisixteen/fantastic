import { test } from "node:test";
import assert from "node:assert/strict";
import { bare } from "./markdown_ast.js";
import { parseInline, parseMarkdown, renderMarkdown, selectedSource, unread } from "../src/bundles/markdown/markdown.js";

// MARKDOWN AND MATH IN A MESSAGE (#1353): each way to mark a formula, what a message being written
// looks like at each length, markup as text, a wrong formula as its source, and a copy that gives
// the source back. Drawn into a small DOM stand-in; the browser test looks at the real one.

class N {
  parentNode = null;
  remove() {
    const all = this.parentNode?.childNodes;
    if (all === undefined) return;
    all.splice(all.indexOf(this), 1);
    this.parentNode = null;
  }
}
class T extends N {
  nodeType = 3;
  constructor(data) {
    super();
    this.data = data;
  }
  get length() {
    return this.data.length;
  }
  get textContent() {
    return this.data;
  }
}
class E extends N {
  nodeType = 1;
  childNodes = [];
  dataset = {};
  attrs = {};
  style = {};
  className = "";
  constructor(tag) {
    super();
    this.tagName = tag;
  }
  appendChild(c) {
    if (c.tagName === "#fragment") {
      for (const x of [...c.childNodes]) this.appendChild(x);
      return c;
    }
    c.remove();
    c.parentNode = this;
    this.childNodes.push(c);
    return c;
  }
  setAttribute(k, v) {
    this.attrs[k] = v;
  }
  addEventListener() {}
  get textContent() {
    return this.childNodes.map((c) => c.textContent).join("");
  }
  set textContent(v) {
    for (const c of [...this.childNodes]) c.remove();
    if (v !== "") this.appendChild(new T(v));
  }
  all(tag) {
    return this.childNodes.flatMap((c) => (c instanceof E ? [...(c.tagName === tag ? [c] : []), ...c.all(tag)] : []));
  }
  cls(name) {
    return this.childNodes.flatMap((c) => (c instanceof E ? [...(c.className.split(" ").includes(name) ? [c] : []), ...c.cls(name)] : []));
  }
}
// what the renderer is given, and what KaTeX reads from the page
const doc = {
  createElement: (tag) => new E(tag),
  createElementNS: (_ns, tag) => new E(tag),
  createDocumentFragment: () => new E("#fragment"),
  createTextNode: (v) => new T(v),
};
globalThis.document = doc;

const draw = (md, root) => renderMarkdown(parseMarkdown(md), doc, {}, root);
const math = (md) => {
  const root = draw(md);
  return root.cls("md-math").map((e) => ({ block: e.className.includes("md-block"), drawn: e.cls("katex").length === 1, text: e.textContent }));
};
/** The formulas of a text, as parsed: [tex, on its own]. */
const tex = (md) => {
  const out = [];
  const walk = (x) => {
    if (Array.isArray(x)) x.forEach(walk);
    else if (x !== null && typeof x === "object") {
      if (x.t === "math") out.push([x.v, x.display]);
      else Object.values(x).forEach(walk);
    }
  };
  walk(parseMarkdown(md));
  return out;
};

test("math in a line: $…$, \\(…\\) and $`…`$, drawn by KaTeX among the words", () => {
  assert.deepEqual(tex("so $a_1 + b$ and \\(c^2\\) and $`d*e`$ hold"), [["a_1 + b", false], ["c^2", false], ["d*e", false]]);
  assert.deepEqual(math("so $a_1$ and \\(c^2\\)").map((m) => [m.block, m.drawn]), [[false, true], [false, true]]);
});

test("math on its own lines: $$…$$, \\[…\\], a named environment and a math fence; also with no empty line before it", () => {
  for (const [md, v] of [
    ["$$x^2$$", "x^2"],
    ["$$\nx^2\n$$", "x^2"],
    ["\\[\nx^2\n\\]", "x^2"],
    ["\\[ x^2 \\]", "x^2"],
    ["\\begin{align}\na &= b \\\\\nc &= d\n\\end{align}", "\\begin{align}\na &= b \\\\\nc &= d\n\\end{align}"],
    ["```math\nx^2\n```", "x^2"],
    ["so:\n$$\nx^2\n$$\nand on", "x^2"],
    ["in the middle $$x^2$$ of a line", "x^2"],
    ["- an item\n  $$\n  x^2\n  $$", "x^2"],
  ]) {
    assert.deepEqual(tex(md), [[v, true]], md);
    assert.deepEqual(math(md).map((m) => [m.block, m.drawn]), [[true, true]], md);
  }
});

test("a dollar that marks no formula is a dollar: prices, shell names, code, an escaped one, and one nothing closes", () => {
  for (const md of ["it costs $5 and $10", "US$5, then A$6", "$HOME/$USER", "from $5-$10", "`$a$`", "$5 `a$` b", "\\$a\\$", "a $ b $ c", "$x", "$$ is money"]) {
    assert.deepEqual(tex(md), [], md);
  }
  assert.equal(draw("it costs $5 and $10").textContent, "it costs $5 and $10");
});

test("no sign inside a formula or a code span is Markdown", () => {
  assert.deepEqual(bare(parseInline("$a*b*c$ and `*d*`")), [{ t: "math", v: "a*b*c", display: false }, { t: "text", v: " and " }, { t: "code", v: "*d*" }]);
});

test("a formula with a mistake in it is its source, signs and all, and what stands around it is drawn", () => {
  for (const md of ["$\\frac{a}$", "$$\\nosuchthing{a}$$", "\\(a^\\)", "\\[ \\left( x \\]"]) {
    const root = draw(`**before** ${md} after`);
    assert.equal(root.textContent, `before ${md} after`, md);
    assert.equal(root.cls("md-wrong").length, 1, md);
    assert.equal(root.all("strong").length, 1, md);
  }
  const deep = `$${"{".repeat(20000)}a${"}".repeat(20000)}$`;
  assert.equal(draw(deep).textContent.length, deep.length, "one nested past any stack too");
});

test("a formula asks for no link, picture or attribute of its own", () => {
  const root = draw("$\\href{javascript:alert(1)}{x}$ $\\includegraphics{https://e.com/x.png}$ $\\htmlClass{a}{x}$");
  assert.equal(root.all("a").length + root.all("img").length, 0);
});

test("markup is text: no element comes from a tag, an entity or a script in the message", () => {
  const md = '<script>alert(1)</script> <img src=x onerror="alert(1)"> <b>b</b> &lt;';
  const root = draw(md);
  assert.equal(root.textContent, md);
  assert.deepEqual(root.childNodes.map((c) => c.tagName), ["p"]);
  assert.equal(root.childNodes[0].childNodes.length, 1, "one run of text");
});

test("a link that is followed goes to the web or to mail; any other is its text", () => {
  const root = draw("[a](https://e.com/x_(y)) [b](javascript:alert(1)) <https://e.com/c> https://e.com/d_e. (see https://e.com/f)");
  assert.deepEqual(root.all("a").map((a) => [a.textContent, a.href]), [
    ["a", "https://e.com/x_(y)"],
    ["https://e.com/c", "https://e.com/c"],
    ["https://e.com/d_e", "https://e.com/d_e"],
    ["https://e.com/f", "https://e.com/f"],
  ]);
  assert.ok(root.all("a").every((a) => a.target === "_blank" && a.rel === "noopener noreferrer"));
});

test("emphasis pairs as in CommonMark: both at once, one in the other, none inside code; strikethrough; a tilde alone is text", () => {
  const t = (v) => ({ t: "text", v });
  assert.deepEqual(bare(parseInline("***a***")), [{ t: "em", c: [{ t: "strong", c: [t("a")] }] }]);
  assert.deepEqual(bare(parseInline("**a *b* c**")), [{ t: "strong", c: [t("a "), { t: "em", c: [t("b")] }, t(" c")] }]);
  assert.deepEqual(bare(parseInline("**a `**` b**")), [{ t: "strong", c: [t("a "), { t: "code", v: "**" }, t(" b")] }]);
  assert.deepEqual(bare(parseInline("~~a~~ ~b~ ~5")), [{ t: "del", c: [t("a")] }, t(" ~b~ ~5")]);
  assert.deepEqual(bare(parseInline("``a ` b``")), [{ t: "code", v: "a ` b" }]);
  assert.deepEqual(bare(parseInline("[**a** b](c.md)")), [{ t: "link", href: "c.md", c: [{ t: "strong", c: [t("a")] }, t(" b")] }]);
});

test("a line break: two spaces or a backslash at a line's end; a line end alone stays a line end", () => {
  assert.deepEqual(bare(parseInline("a  \nb\\\nc\nd")), [{ t: "text", v: "a" }, { t: "br" }, { t: "text", v: "b" }, { t: "br" }, { t: "text", v: "c\nd" }]);
});

test("lists: tasks with their boxes, a number to start from, items of several lines", () => {
  const root = draw("- [ ] a\n- [x] b\n- c\n\n4. d\n5. e\n   more\n\n   ```js\n   let a;\n   ```");
  assert.deepEqual(root.all("input").map((i) => [i.type, i.checked, i.disabled]), [["checkbox", false, true], ["checkbox", true, true]]);
  assert.equal(root.all("ol")[0].start, 4);
  assert.equal(root.all("pre")[0].textContent, "let a;", "the code keeps its own indent only");
});

test("a year that starts a wrapped line makes no list of it; a bullet or a 1. does", () => {
  assert.deepEqual(parseMarkdown("it was in\n1986. Then").map((b) => b.t), ["para"]);
  assert.deepEqual(parseMarkdown("we do:\n1. this\n2. that").map((b) => b.t), ["para", "list"]);
});

test("a table: how its columns stand, a bar inside a cell, rows too long or too short, and none out of a head alone", () => {
  const root = draw("so:\n| a | b | c |\n|:--|:-:|--:|\n| x \\| y | `1` |\n| 1 | 2 | 3 | 4 |");
  assert.deepEqual(root.childNodes.map((c) => c.tagName), ["p", "div"]);
  assert.deepEqual(root.all("th").map((c) => c.dataset.align), ["left", "center", "right"]);
  assert.deepEqual(root.all("tr").map((r) => r.childNodes.map((c) => c.textContent)), [["a", "b", "c"], ["x | y", "1", ""], ["1", "2", "3"]]);
  assert.deepEqual(parseMarkdown("| a | b |\n|---|").map((b) => b.t), ["para"]);
});

test("a code block names its language as people do; one the page does not know is its text", () => {
  const root = draw("```python\nx = 1\n```\n\n```nosuch\nlet a;\n```\n\n```constructor\nx\n```");
  const [py, no, odd] = root.all("pre");
  assert.ok(py.all("span").some((s) => s.className === "tk-num"));
  assert.deepEqual([no.all("span").length, no.textContent, odd.textContent], [0, "let a;", "x"]);
});

test("every start of a message can be drawn, keeps all its words, and what is not closed yet is its source", () => {
  const md = "# Head\n\nSome **bold** and *it* with `code`, [l](https://e.com) and $a^2$.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n$$\n\\frac{a}{b}\n$$\n\n```js\nlet a = 1;\n```\n\n1. one\n   - two\n> q\n";
  const root = doc.createElement("div");
  for (let n = 0; n <= md.length; n++) {
    draw(md.slice(0, n), root);
    const once = draw(md.slice(0, n));
    assert.equal(root.textContent, once.textContent, `drawn as it grows and at once: ${n}`);
  }
  assert.equal(draw("so **bol").textContent, "so **bol");
  assert.equal(draw("so $\\frac{a").textContent, "so $\\frac{a");
  assert.equal(draw("$$\n\\frac{a_1}{b_1} *").textContent, "$$\n\\frac{a_1}{b_1} *", "no sign in a formula still open is Markdown");
  assert.equal(draw("```js\nlet a").all("pre")[0].textContent, "let a", "code still open is code");
});

test("a message that grows keeps the nodes of its finished blocks", () => {
  const root = draw("one\n\n$$x$$\n\nthr");
  const [one, two, three] = root.childNodes;
  draw("one\n\n$$x$$\n\nthree\n\nfour", root);
  assert.equal(root.childNodes.length, 4);
  assert.ok(root.childNodes[0] === one && root.childNodes[1] === two && root.childNodes[2] !== three);
});

test("a long text of signs that never pair is read in a moment, and deep nesting is bounded", () => {
  const n = 20000;
  const started = performance.now();
  for (const md of ["*a ", "[", "![", "$a ", "`a ``", "\\(", "\\[", "**a* ", "~~a ", "[a](", "<https://", "| - ", "$$\n", "a  \n", "- ", "(https://e.com/)))"]) draw(md.repeat(n));
  for (const md of [`${"*a ".repeat(n)}${"b* ".repeat(n)}`, "> ".repeat(n), Array.from({ length: 300 }, (_, i) => `${"  ".repeat(i)}- a`).join("\n")]) draw(md);
  assert.ok(performance.now() - started < 10000, `${performance.now() - started} ms`);
});

// ─── a copy ────────────────────────────────────────────────────────────────

/** The range from character `a` of the text node that holds `from` to the end of `to`. */
function range(root, from, to) {
  const leaves = [];
  const walk = (n) => (n instanceof T ? leaves.push(n) : n.childNodes.forEach(walk));
  walk(root);
  const start = leaves.findIndex((l) => l.data.includes(from));
  const end = leaves.findLastIndex((l) => l.data.includes(to));
  const inside = (n) => {
    const own = leaves.map((l, i) => [l, i]).filter(([l]) => {
      for (let p = l; p !== null; p = p.parentNode) if (p === n) return true;
      return false;
    }).map(([, i]) => i);
    return own.length > 0 && own[0] <= end && own[own.length - 1] >= start;
  };
  return {
    startContainer: leaves[start],
    startOffset: leaves[start].data.indexOf(from),
    endContainer: leaves[end],
    endOffset: leaves[end].data.lastIndexOf(to) + to.length,
    intersectsNode: inside,
  };
}

test("a copy gives the source: of the whole message, of blocks taken whole, and of the parts of a line", () => {
  const md = "# Head\n\nSome **bold** words and $a^2$ here.\n\n- one\n- *two*\n\n```js\nlet a;\n```\n";
  const root = draw(md);
  const copy = (a, b) => selectedSource(root, md, range(root, a, b));
  assert.equal(copy("Head", ";"), md, "all of it, to the last line end");
  assert.equal(copy("Head", "two"), "# Head\n\nSome **bold** words and $a^2$ here.\n\n- one\n- *two*");
  assert.equal(copy("bold", "bold"), "**bold**");
  assert.equal(copy("ol", "ol"), "ol", "a part of a word is that part");
  assert.equal(copy("words", "here"), "words and $a^2$ here", "a formula is copied whole");
  assert.equal(copy("here", "one"), "here.\n\n- one");
  assert.equal(copy("two", "two"), "- *two*");
});

test("a copy of a table's rows and of a wrong formula is what was written", () => {
  const md = "| a | b |\n|---|--:|\n| **1** | 2 |\n| 3 | 4 |\n\n$\\frac{a}$";
  const root = draw(md);
  assert.equal(selectedSource(root, md, range(root, "a", "2")), "| a | b |\n|---|--:|\n| **1** | 2 |");
  assert.equal(selectedSource(root, md, range(root, "\\frac", "}$")), "\\frac{a}$");
});

// ─── the paths in a message (#1374) ────────────────────────────────────────

/** `md` drawn with the `path` hook, which puts a button named Open after (in a code block: into) the element it is handed. */
function withPaths(md, root) {
  const calls = [];
  const out = renderMarkdown(parseMarkdown(md), doc, {
    path: (e, found) => {
      calls.push({ tag: e.tagName, text: e.textContent, paths: found.map((f) => f.path + (f.line !== undefined ? `:${f.line}` : "")) });
      const b = unread(new E("button"));
      b.appendChild(new T("Open"));
      if (e.tagName === "pre") e.appendChild(b);
      else {
        const all = e.parentNode.childNodes;
        b.parentNode = e.parentNode;
        all.splice(all.indexOf(e) + 1, 0, b);
      }
    },
  }, root);
  return { root: out, calls };
}

test("the path hook is called for a path in running text, in a code span and in a code block", () => {
  const md = "The plot is /work/plots/a.png, and **/work/b/c.md** too.\n\nSee `/work/my plots/d e.png` and `ls -la`.\n\n```\nTraceback: /work/src/run.py:42\n```\n\n- an item: plots/f.png\n\n| a |\n|---|\n| /work/t/u.csv |";
  const { root, calls } = withPaths(md);
  assert.deepEqual(calls, [
    { tag: "span", text: "/work/plots/a.png", paths: ["/work/plots/a.png"] },
    { tag: "span", text: "/work/b/c.md", paths: ["/work/b/c.md"] },
    { tag: "code", text: "/work/my plots/d e.png", paths: ["/work/my plots/d e.png"] },
    { tag: "pre", text: "Traceback: /work/src/run.py:42", paths: ["/work/src/run.py:42"] },
    { tag: "span", text: "plots/f.png", paths: ["plots/f.png"] },
    { tag: "span", text: "/work/t/u.csv", paths: ["/work/t/u.csv"] },
  ]);
  assert.equal(root.cls("md-path").length, 4);
});

test("a path inside a link, and a web address, are handed to no hook", () => {
  assert.deepEqual(withPaths("[the file /work/a/b.md](https://example.org/x/y.md) and https://example.org/a/b.png").calls, []);
});

test("with no path hook the drawing is what it was: no span, the same text", () => {
  const md = "The plot is /work/plots/a.png and `/work/b/c.md`.";
  const plain = draw(md);
  assert.equal(plain.cls("md-path").length, 0);
  assert.equal(plain.all("p")[0].childNodes.length, 3, "the words, the code span, the full stop");
  assert.equal(plain.textContent, "The plot is /work/plots/a.png and /work/b/c.md.");
});

test("a copy of a message with Open buttons gives its source, with no Open in it", () => {
  const md = "The plot is /work/plots/a.png and `/work/b/c.md` here.\n\n```\n/work/src/run.py:42\n```\n";
  const { root } = withPaths(md);
  assert.equal(root.all("button").length, 3);
  const copy = (a, b) => selectedSource(root, md, range(root, a, b));
  assert.equal(copy("The plot", "run.py:42"), md);
  assert.equal(copy("plot is", "here"), "plot is /work/plots/a.png and `/work/b/c.md` here");
  assert.equal(copy("/work/plots", "a.png"), "/work/plots/a.png");
  // the words of a code block taken up to their end, the row of buttons under them not: still the whole block
  assert.equal(copy("/work/src", "run.py:42"), "```\n/work/src/run.py:42\n```");
});

test("a message drawn again keeps the button of a block that did not change", () => {
  const first = withPaths("See /work/a/b.md now.\n\nMore");
  const button = first.root.all("button")[0];
  const again = withPaths("See /work/a/b.md now.\n\nMore words", first.root);
  assert.equal(again.root, first.root);
  assert.equal(again.root.all("button")[0], button);
  assert.deepEqual(again.calls, [], "the block with the path was not drawn again");
});

// ─── a message being written (#1520) ───────────────────────────────────────

/** All there is to see of a drawn node, and what a copy of it gives. */
const look = (n) => (n instanceof T ? n.data : { tag: n.tagName, cls: n.className, data: n.dataset, attrs: n.attrs, start: n.start, checked: n.checked, title: n.title, copy: selectedCopy(n), in: n.childNodes.map(look) });
const selectedCopy = (n) => (n.tagName === "div" && n.className === "md" && n.textContent !== "" ? selectedSource(n, n.whole, everything(n)) : undefined);
/** A range over every node but the last text: each block, item and row before it is taken whole, and the last one's words. */
function everything(root) {
  const leaves = [];
  const walk = (n) => (n instanceof T ? leaves.push(n) : n.childNodes.forEach(walk));
  walk(root);
  const last = leaves.at(-1);
  return { startContainer: leaves[0], startOffset: 0, endContainer: last, endOffset: Math.max(1, last.data.length - 1), intersectsNode: () => true };
}

// pieces of Markdown that open, close and cut each other short
const BITS = ["word ", "two words", "\n", "\n", "\n\n", "\r\n", "\r", "  ", "$$", "$", "\\[", "\\]", "\n$$\n", "\\begin{align}", "\\end{align}", "```", "```rs\n", "\n```\n", "```math\n", "  ```js\n", "~~~sh\n", "~~~", "`", "- ", "\n- ", "\n  - ", "* ", "1. ", "\n2. ", "- [x] ", "> ", "\n> ", "# ", "\n## h\n", "---", "| a | b |\n", "|---|:-:|\n", "| 1 | *2* |\n", "|", "*", "**", "_", "~~", "[l](https://e.com)", "https://e.com/a ", "/* ", "*/", "//", "#", "'", '"', '"""', "'''", "\\", "fn main() { let x = 1", ".5e", "+3; }", "<!-", "- -->", "é😀", "key: v # c\n", "0x", "1F"];

test("a message read and drawn piece by piece is, at every length, what the whole of it is read and drawn as (#1520)", () => {
  let seed = 7;
  const rnd = (n) => (seed = (seed * 48271) % 2147483647) % n;
  const texts = Array.from({ length: 700 }, () => Array.from({ length: 4 + rnd(40) }, () => BITS[rnd(BITS.length)]).join(""));
  texts.push("a\n2. b|\n- -->", "\n\n```js\nlet a\n", "x\n$$ a\n- b\n$$\nc");
  // a code block of each language, with what a language may leave open
  for (const lang of ["js", "json", "py", "rs", "sh", "yaml", "css", "html", "md", "", "unknown"]) for (let i = 0; i < 12; i++) texts.push(`so:\n\`\`\`${lang}\n${Array.from({ length: 30 }, () => BITS[rnd(BITS.length)].replace(/^\s*[`~]{3}.*$/m, "x")).join("")}\n\`\`\`\n\nand *then*`);
  for (const text of texts) {
    let root, ast;
    for (let n = 0; n <= text.length; n = n === text.length ? n + 1 : Math.min(text.length, n + 1 + rnd(9))) {
      const now = text.slice(0, n), whole = parseMarkdown(now);
      ast = parseMarkdown(now, ast);
      assert.deepEqual(ast, whole, `read: ${JSON.stringify(now)}`);
      root = renderMarkdown(ast, doc, {}, root);
      const once = renderMarkdown(whole, doc, {});
      root.whole = once.whole = now;
      assert.deepEqual(look(root), look(once), `drawn: ${JSON.stringify(now)}`);
    }
  }
});

/** What `run` costs: the regular expressions run and the elements and texts made. */
function work(run) {
  const was = RegExp.prototype.exec, { createElement, createTextNode } = doc;
  const n = { read: 0, made: 0 };
  RegExp.prototype.exec = function (s) { n.read++; return was.call(this, s); };
  doc.createElement = (t) => (n.made++, createElement(t));
  doc.createTextNode = (t) => (n.made++, createTextNode(t));
  try {
    run();
  } finally {
    RegExp.prototype.exec = was;
    Object.assign(doc, { createElement, createTextNode });
  }
  return n;
}

test("an answer of 40,000 characters in pieces is read and coloured about once, whatever it is made of (#1520)", () => {
  const code = Array.from({ length: 1000 }, (_, i) => `    let row_${i} = "v${i}"; // step ${i}`).join("\n");
  const kinds = {
    "one code block": `Here it is:\n\`\`\`rust\n${code}\n\`\`\`\nDone.`,
    paragraphs: Array.from({ length: 200 }, (_, i) => `Part ${i} says **so** with \`code ${i}\` and ${"more words ".repeat(14)}.`).join("\n\n"),
    "one list": Array.from({ length: 400 }, (_, i) => `- item ${i} is *long* and has \`code ${i}\` in it, ${"and words ".repeat(5)}`).join("\n"),
    "a table": `| a | b |\n|---|---|\n${Array.from({ length: 800 }, (_, i) => `| row ${i} of **it** | \`v${i}\` and some more words here |`).join("\n")}`,
    "code in a list": `1. so\n\n   \`\`\`rust\n${code.replace(/^/gm, "   ")}\n   \`\`\`\n2. done`,
  };
  const cost = {};
  for (const [kind, text] of Object.entries(kinds)) {
    const once = work(() => draw(text));
    let root, ast;
    const grown = work(() => {
      for (let n = 0; n < text.length + 50; n += 50) {
        ast = parseMarkdown(text.slice(0, n), ast);
        root = renderMarkdown(ast, doc, {}, root);
      }
    });
    cost[kind] = { characters: text.length, once, grown };
  }
  const said = JSON.stringify(cost);
  // (a paragraph is drawn anew with each piece of it)
  for (const [kind, { once, grown }] of Object.entries(cost)) assert.ok(grown.made < (kind === "paragraphs" ? 6 : 3) * once.made, `${kind}: made ${said}`);
  // the lines of a list are looked at again, their words are not; what stands at the top of the answer is not looked at
  for (const kind of ["one code block", "paragraphs"]) assert.ok(cost[kind].grown.read < 6 * cost[kind].once.read, `${kind}: read ${said}`);
});

test("code being written keeps the nodes of what is coloured, and its block stays one node to its end (#1520)", () => {
  let ast, root;
  const grow = (md) => {
    ast = parseMarkdown(md, ast);
    return (root = renderMarkdown(ast, doc, {}, root));
  };
  grow("So:\n```js\nlet a = 1;\nlet b");
  const pre = root.all("pre")[0], let_ = pre.cls("tk-kw")[0];
  assert.equal(let_.textContent, "let");
  grow("So:\n```js\nlet a = 1;\nlet b = 2;\n``");
  grow("So:\n```js\nlet a = 1;\nlet b = 2;\n```\n\nDone");
  assert.ok(root.all("pre")[0] === pre && pre.cls("tk-kw")[0] === let_);
  assert.equal(pre.textContent, "let a = 1;\nlet b = 2;");
});
