// A SMALL SYNTAX LEXER for the previewer and the code blocks of a Markdown text — a regex scan, not a
// parser: it colours keywords, strings, comments, numbers and types well enough
// to read code. Linear, never backtracking across lines: a string left open runs
// to the end of its line, a block comment to the end of the file. Invariant: the
// tokens joined back are exactly the source. Pure.

const EXT = {
  ts: "ts", tsx: "ts", js: "ts", jsx: "ts", mjs: "ts", cjs: "ts", json: "json", jsonc: "json",
  py: "py", rs: "rs", sh: "sh", bash: "sh", zsh: "sh",
  yaml: "yaml", yml: "yaml", toml: "yaml", css: "css", html: "html", htm: "html", xml: "html", svg: "html",
  md: "md", markdown: "md",
};

export function langOf(name) {
  const i = name.lastIndexOf(".");
  if (i <= 0) return "plain";
  const ext = name.slice(i + 1).toLowerCase();
  return Object.hasOwn(EXT, ext) ? EXT[ext] : "plain";
}

/** The names a code block's language goes by, past the file extensions. */
const NAMES = { javascript: "ts", typescript: "ts", python: "py", python3: "py", rust: "rs", shell: "sh", console: "sh", json5: "json" };

/** The language a code block names (```` ```python ````), `plain` when it is none of these. */
export function langNamed(name) {
  const n = name.toLowerCase();
  return Object.hasOwn(NAMES, n) ? NAMES[n] : langOf(`x.${n}`);
}

const words = (s) => new Set(s.split(" "));
const KEYWORDS = {
  ts: words("const let var function return if else for while do switch case break continue new class extends implements interface type enum import export from as default async await try catch finally throw typeof instanceof in of void null undefined true false this super static readonly public private protected declare namespace yield delete"),
  json: words("true false null"),
  py: words("def class return if elif else for while in not and or is import from as with try except finally raise pass break continue lambda yield None True False async await global nonlocal del assert"),
  rs: words("fn let mut const static struct enum impl trait pub use mod crate self super match if else for while loop break continue return as in where move ref async await dyn type unsafe true false Self"),
  sh: words("if then else elif fi for while do done case esac function in return export local echo cd exit set unset source"),
  yaml: words("true false null yes no on off"),
  css: words("important"),
  html: words(""),
  md: words(""),
  plain: words(""),
};

/** Comment openers per language: line comment marker, and a block pair when it has one. */
const LINE = { ts: "//", json: null, py: "#", rs: "//", sh: "#", yaml: "#", css: null, html: null, md: null, plain: null };
const BLOCK = { ts: ["/*", "*/"], json: null, py: null, rs: ["/*", "*/"], sh: null, yaml: null, css: ["/*", "*/"], html: ["<!--", "-->"], md: null, plain: null };

const IDENT = /[A-Za-z_$][\w$]*/y;
const NUMBER = /(?:0[xX][0-9a-fA-F_]+|\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?)/y;
const SPACE = /\s+/y;

function at(re, s, i) {
  re.lastIndex = i;
  const m = re.exec(s);
  return m === null ? null : m[0];
}

export function tokens(src, lang) {
  if (lang === "plain") return src === "" ? [] : [{ k: "plain", t: src }];
  const out = [];
  lexed(src, lang, 0, out);
  return out;
}

/** How many characters past its end a token's rule reads at most (`<` is no comment for want of the third one after it). */
const READS = 3;
/** A text still being written is read again from the last token that ends this far before its end: what stands before it cannot
 *  change any more, nor when the code block's closing marks, read as code while they came, leave it. */
const AHEAD = READS + 5;

/** Puts the tokens of `src` from place `i` on behind those in `out`. Answers the place a longer text may be read on from:
 *  `{i, n, len}`, with `n` tokens in `out` by then, the last of them `len` long (it may have grown since). */
function lexed(src, lang, i, out) {
  const push = (k, t) => {
    if (t === "") return;
    const last = out[out.length - 1];
    if (last !== undefined && last.k === k) last.t += t;
    else out.push({ k, t });
  };
  const kw = KEYWORDS[lang];
  const line = LINE[lang];
  const block = BLOCK[lang];
  const n = src.length;
  const stay = { i, n: out.length, len: out.length > 0 ? out[out.length - 1].t.length : 0 };
  while (i < n) {
    if (i <= n - AHEAD) {
      stay.i = i;
      stay.n = out.length;
      stay.len = out.length > 0 ? out[out.length - 1].t.length : 0;
    }
    const c = src[i];
    // comments
    if (block !== null && src.startsWith(block[0], i)) {
      const end = src.indexOf(block[1], i + block[0].length);
      const stop = end < 0 ? n : end + block[1].length;
      push("com", src.slice(i, stop));
      i = stop;
      continue;
    }
    if (line !== null && src.startsWith(line, i) && (lang !== "yaml" && lang !== "sh" ? true : i === 0 || /\s/.test(src[i - 1]))) {
      let stop = src.indexOf("\n", i);
      if (stop < 0) stop = n;
      push("com", src.slice(i, stop));
      i = stop;
      continue;
    }
    // python's triple-quoted strings come first: the single-quote rule below would read `""` as an empty string
    if (lang === "py" && (src.startsWith('"""', i) || src.startsWith("'''", i))) {
      const q = src.slice(i, i + 3);
      const end = src.indexOf(q, i + 3);
      const stop = end < 0 ? n : end + 3;
      push("str", src.slice(i, stop));
      i = stop;
      continue;
    }
    // strings: to the closing quote on the same line, else to the end of the line
    // (prose has apostrophes: markdown takes none, html only double quotes)
    const quoted = lang === "md" ? false : lang === "html" ? c === '"' : c === '"' || c === "'" || (c === "`" && (lang === "ts" || lang === "sh"));
    if (quoted) {
      let j = i + 1;
      if (c === "`" && lang === "ts") {
        // a template literal may span lines
        while (j < n && src[j] !== "`") j += src[j] === "\\" ? 2 : 1;
        j = Math.min(n, j + 1);
      } else {
        while (j < n && src[j] !== c && src[j] !== "\n") j += src[j] === "\\" && j + 1 < n && src[j + 1] !== "\n" ? 2 : 1;
        if (j < n && src[j] === c) j++;
      }
      push("str", src.slice(i, j));
      i = j;
      continue;
    }
    const sp = at(SPACE, src, i);
    if (sp !== null) {
      push("plain", sp);
      i += sp.length;
      continue;
    }
    if (/\d/.test(c)) {
      const num = at(NUMBER, src, i);
      push("num", num);
      i += num.length;
      continue;
    }
    const id = at(IDENT, src, i);
    if (id !== null) {
      if (lang === "yaml" && /^\s*[-]?\s*$/.test(src.slice(src.lastIndexOf("\n", i - 1) + 1, i)) && src[i + id.length] === ":") push("type", id);
      else if (kw.has(id)) push("kw", id);
      else if (lang === "css" || lang === "html" || lang === "md") push("plain", id);
      else if (/^[A-Z]/.test(id)) push("type", id);
      else push("plain", id);
      i += id.length;
      continue;
    }
    push(/[{}()[\];,.:<>=+\-*/%!&|^~?@#]/.test(c) ? "punct" : "plain", c);
    i++;
  }
  return stay;
}

const KIND = { kw: "kw", str: "str", com: "com", num: "num", type: "type", punct: "punct" };

/** The node of a token, put behind what `into` holds. */
function drawn(t, doc, into) {
  const k = KIND[t.k];
  if (k === undefined) return into.appendChild(doc.createTextNode(t.t));
  const s = doc.createElement("span");
  s.className = `tk-${k}`;
  s.textContent = t.t;
  return into.appendChild(s);
}

/** Highlighted source as nodes in `into`: spans of the token classes, the text exactly as given. */
export function highlighted(src, lang, doc, into) {
  for (const t of tokens(src, lang)) drawn(t, doc, into);
}

/** What an element holds of the source `highlightedOn` drew in it: `{src, lang, i, last, nodes}` — the place to read on
 *  from, the token that ends there (`{k, t, shown}`: as far as it stays, and as it is drawn; null: none) with its node
 *  first in `nodes`, then the nodes after it. */
const HELD = new WeakMap();

/** `highlighted`, for a source that grows: called again for the same element, it reads and draws only what may have
 *  changed, and the nodes before that stay. What it holds in the end is what `highlighted` makes of the whole. */
export function highlightedOn(src, lang, doc, into) {
  if (lang === "plain") return uncoloured(src, into);
  const had = HELD.get(into);
  const on = had !== undefined && had.lang === lang && src.length >= had.i + READS && src.startsWith(had.src.slice(0, had.i + READS));
  if (had !== undefined && !on) into.textContent = "";
  const { i, last, nodes: after } = on ? had : { i: 0, last: null, nodes: [] };
  const out = last === null ? [] : [{ k: last.k, t: last.t }];
  const stay = lexed(src, lang, i, out);
  for (const n of after.slice(last === null ? 0 : 1)) n.remove();
  const nodes = out.map((t, at) => (at === 0 && last !== null ? after[0] : drawn(t, doc, into)));
  if (last !== null && last.shown !== out[0].t) nodes[0][KIND[last.k] === undefined ? "data" : "textContent"] = out[0].t;
  const end = stay.n > 0 ? out[stay.n - 1] : null;
  HELD.set(into, { src, lang, i: stay.i, last: end === null ? null : { k: end.k, t: end.t.slice(0, stay.len), shown: end.t }, nodes: nodes.slice(Math.max(0, stay.n - 1)) });
}

/** The source in `into` in no colours. */
export function uncoloured(src, into) {
  HELD.delete(into);
  into.textContent = src;
}
