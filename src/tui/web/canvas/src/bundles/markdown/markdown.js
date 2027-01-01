import { norm, parentOf } from "../files/paths.js";
import { codePaths, foundPaths } from "./found_paths.js";
import { highlightedOn, langNamed, uncoloured } from "./highlight.js";
import { drawMath } from "./math.js";

// MARKDOWN AND MATH, for the chat's messages and the previewer (#1353): a small parser to a block
// AST, and a renderer that builds nodes with `createElement` and `textContent` ONLY — the text
// never reaches `innerHTML`, so markup in it is shown as text. Not all of CommonMark: headings,
// paragraphs, bullet, numbered and task lists (nested by indent), fenced code with its language
// highlighted, quotes, rules, tables with their alignment; inline emphasis, strong, strikethrough,
// code, links, bare addresses, images and hard line breaks. Math is drawn by KaTeX (`math.js`):
//
//   in a line       $…$   \(…\)   $`…`$   (and $$…$$ or \[…\] inside a paragraph)
//   on its own      $$…$$   \[…\]   \begin{env}…\end{env}   a ```math fence
//
// What it does not know stays in the text as it was written; a part not closed yet (a message
// still being written) too. Every pass is linear in the text's length, and nesting is bounded.
//
// Every node keeps `src`, the text it was read from: a copy of a drawn message gives it back
// (`selectedSource`).

const SCHEME = /^[a-z][a-z0-9+.-]*:/i;

/** A link target the previewer will follow: `http(s):`, `mailto:`, or a relative path. Anything else (`javascript:`, `data:`, `file:`, `//host`) is dropped. */
export function linkKind(href) {
  const h = href.trim();
  if (h === "") return null;
  if (/^https?:\/\//i.test(h)) return "web";
  if (/^mailto:/i.test(h)) return "mail";
  if (h.startsWith("#")) return "anchor";
  if (h.startsWith("//") || h.startsWith("/") || h.startsWith("\\") || SCHEME.test(h)) return null;
  return "file";
}

/** A relative `href` from the markdown file in folder `dir`, as a project path; null when it leaves the project. */
export function resolveRel(dir, href) {
  const bare = href.split(/[?#]/)[0];
  // no path at all (a query or an anchor alone) is not the folder: nothing to open
  if (bare.split("/").every((seg) => seg === "" || seg === ".")) return null;
  const parts = (dir === "" ? [] : dir.split("/")).slice();
  for (const seg of bare.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (parts.length === 0) return null;
      parts.pop();
    } else parts.push(seg);
  }
  const p = norm(parts.join("/"));
  return p === "" ? null : p;
}

// ─── inline ──────────────────────────────────────────────────────────────

/** How deep emphasis, and how deep quotes and lists, may nest: past it a sign stays text. */
const DEEP = 16;

const ESCAPED = /[!-/:-@[-`{-~]/;
const SPACE = /\s/;
const PUNCT = /[\p{P}\p{S}]/u;
const WORD = /[\p{L}\p{N}_]/u;
/** A run of characters that start nothing. */
const PLAIN = /[^\\`*_~$[\]!<hH\n]+/y;
const TICKS = /`+/y;
const ADDRESS = /https?:\/\/[^\s<>`"[\]]+/iy;
const ANGLED = /<((?:https?:\/\/|mailto:)[^\s<>]+)>/iy;
const TARGET = /\(\s*(?:<([^<>\n]+)>|((?:[^\s()<>]|\([^\s()<>]*\))+))(?:\s+(?:"[^"]*"|'[^']*'))?\s*\)/y;

const at = (re, s, i) => {
  re.lastIndex = i;
  return re.exec(s);
};

/** Finds the next `mark` at or after a place that only moves forward: each part of the text is read once. */
function finder(find) {
  let next = -1;
  return (from) => {
    if (next !== Infinity && next < from) {
      const i = find(from);
      next = i < 0 ? Infinity : i;
    }
    return next;
  };
}

/** A `$` that can close a formula: no space before it, no letter or digit after it (`$5 and $10` are prices). */
function dollarClose(s, from) {
  for (let i = s.indexOf("$", from); i >= 0; i = s.indexOf("$", i + 1)) {
    if (!SPACE.test(s[i - 1]) && s[i - 1] !== "\\" && !WORD.test(s[i + 1] ?? " ")) return i;
  }
  return -1;
}

/** The inline nodes of `s`: `text`, `em`, `strong`, `del`, `code`, `math`, `link`, `image`, `br`. */
export function parseInline(s) {
  // what was read so far, in order: a finished node, a run of text, or signs that may still pair up
  const items = [];
  const brackets = []; // the open `[` and `![`, as places in `items`
  const text = (v) => {
    const last = items[items.length - 1];
    if (last !== undefined && last.k === "text") last.v += v;
    else items.push({ k: "text", v });
  };
  const node = (n, a, b) => {
    items.push({ k: "node", node: { ...n, src: s.slice(a, b) }, deep: 0 });
    return b;
  };
  const unclosed = new Set(); // the lengths of a run of backticks nothing closes
  const dollar = finder((i) => dollarClose(s, i));
  const dollars = finder((i) => s.indexOf("$$", i));
  const tick = finder((i) => s.indexOf("`", i));
  const paren = finder((i) => s.indexOf("\\)", i));
  const square = finder((i) => s.indexOf("\\]", i));

  let i = 0;
  while (i < s.length) {
    const c = s[i];
    if (c === "\\") {
      const n = s[i + 1];
      const close = n === "(" ? paren(i + 2) : n === "[" ? square(i + 2) : Infinity;
      if (close !== Infinity && s.slice(i + 2, close).trim() !== "") {
        i = node({ t: "math", v: s.slice(i + 2, close).trim(), display: n === "[" }, i, close + 2);
      } else if (n === "(" || n === "[") {
        text(s.slice(i, i + 2)); // a formula not closed (yet): as it was written
        i += 2;
      } else if (n === "\n") {
        i = node({ t: "br" }, i, i + 2);
      } else if (n !== undefined && ESCAPED.test(n)) {
        text(n);
        i += 2;
      } else {
        text(c);
        i++;
      }
      continue;
    }
    if (c === "\n") {
      const last = items[items.length - 1];
      let a = i;
      while (s[a - 1] === " ") a--;
      if (i - a >= 2 && last !== undefined && last.k === "text") {
        last.v = last.v.slice(0, a - i);
        i = node({ t: "br" }, a, i + 1);
      } else {
        text(c);
        i++;
      }
      continue;
    }
    if (c === "`") {
      const run = at(TICKS, s, i)[0];
      const end = unclosed.has(run.length) ? -1 : closingTicks(s, i + run.length, run.length);
      if (end < 0) {
        unclosed.add(run.length);
        text(run);
        i += run.length;
      } else {
        const v = s.slice(i + run.length, end);
        i = node({ t: "code", v: v.startsWith(" ") && v.endsWith(" ") && v.trim() !== "" ? v.slice(1, -1) : v }, i, end + run.length);
      }
      continue;
    }
    if (c === "$") {
      const f = formula(s, i, dollar, dollars, tick);
      if (f !== null) {
        i = node({ t: "math", v: f.v, display: f.display }, i, f.end);
      } else {
        const run = s[i + 1] === "$" ? 2 : 1;
        text(s.slice(i, i + run));
        i += run;
      }
      continue;
    }
    if (c === "*" || c === "_" || c === "~") {
      let b = i + 1;
      while (s[b] === c) b++;
      const before = s[i - 1] ?? " ";
      const after = s[b] ?? " ";
      const left = !SPACE.test(after) && (!PUNCT.test(after) || SPACE.test(before) || PUNCT.test(before));
      const right = !SPACE.test(before) && (!PUNCT.test(before) || SPACE.test(after) || PUNCT.test(after));
      // `_` inside a word is a part of the word; a single `~` is a tilde
      const open = c === "_" ? left && (!right || PUNCT.test(before)) : left;
      const close = c === "_" ? right && (!left || PUNCT.test(after)) : right;
      if ((c === "~" && b - i !== 2) || (!open && !close)) text(s.slice(i, b));
      else items.push({ k: "sign", c, a: i, b, n: b - i, open, close });
      i = b;
      continue;
    }
    if (c === "[" || (c === "!" && s[i + 1] === "[")) {
      const b = c === "!" ? i + 2 : i + 1;
      brackets.push(items.length);
      items.push({ k: "bracket", image: c === "!", a: i, b, live: true });
      i = b;
      continue;
    }
    if (c === "]") {
      const from = brackets.pop();
      const open = from === undefined ? undefined : items[from];
      const m = open !== undefined && open.live ? at(TARGET, s, i + 1) : null;
      if (m === null) {
        text(c);
        i++;
        continue;
      }
      const end = i + 1 + m[0].length;
      const href = m[1] ?? m[2];
      const inside = items.splice(from).slice(1);
      if (open.image) {
        i = node({ t: "image", href, alt: s.slice(open.b, i) }, open.a, end);
      } else {
        // a link holds no link: an address in its text is that text
        const plain = inside.map((x) => (x.k === "node" && x.node.t === "link" ? { k: "text", v: x.node.src } : x));
        i = node({ t: "link", href, c: paired(plain, s).nodes }, open.a, end);
        for (let k = brackets.length - 1; k >= 0; k--) {
          const b = items[brackets[k]];
          if (b.image) continue;
          if (!b.live) break; // the ones before it went with an earlier link
          b.live = false;
        }
      }
      continue;
    }
    if (c === "<") {
      const m = at(ANGLED, s, i);
      if (m !== null) {
        i = node({ t: "link", href: m[1], c: [{ t: "text", v: m[1] }] }, i, i + m[0].length);
        continue;
      }
    }
    if ((c === "h" || c === "H") && !WORD.test(s[i - 1] ?? " ")) {
      const m = at(ADDRESS, s, i);
      const url = m === null ? "" : trimmedAddress(m[0]);
      if (/^https?:\/\/[^/]/i.test(url)) {
        i = node({ t: "link", href: url, c: [{ t: "text", v: url }] }, i, i + url.length);
        continue;
      }
    }
    const run = at(PLAIN, s, i);
    const v = run === null ? c : run[0];
    text(v);
    i += v.length;
  }
  return paired(items, s).nodes;
}

/** Where a run of exactly `n` backticks starts, from `i` on; -1 when there is none. */
function closingTicks(s, i, n) {
  for (let j = s.indexOf("`", i); j >= 0; j = s.indexOf("`", j)) {
    const run = at(TICKS, s, j)[0].length;
    if (run === n) return j;
    j += run;
  }
  return -1;
}

/** The formula that opens with the `$` at `i`: `{v, display, end}`, or null when the sign is text. */
function formula(s, i, dollar, dollars, tick) {
  if (s[i + 1] === "$") {
    const close = dollars(i + 2);
    const v = close === Infinity ? "" : s.slice(i + 2, close).trim();
    return v === "" ? null : { v, display: true, end: close + 2 };
  }
  if (WORD.test(s[i - 1] ?? " ")) return null; // US$5
  if (s[i + 1] === "`") {
    const close = tick(i + 2);
    return close > i + 2 && s[close + 1] === "$" ? { v: s.slice(i + 2, close), display: false, end: close + 2 } : null;
  }
  if (SPACE.test(s[i + 1] ?? " ")) return null;
  const close = dollar(i + 2);
  // code goes before a formula: `$5 `a$`` is a price and a code span
  if (close === Infinity || tick(i + 1) < close) return null;
  return { v: s.slice(i + 1, close), display: false, end: close + 1 };
}

/** A bare address without the punctuation of the sentence it stands in. */
function trimmedAddress(url) {
  let unpaired = url.split(")").length - url.split("(").length;
  let end = url.length;
  for (; end > 0; end--) {
    if (url[end - 1] === ")" && unpaired > 0) unpaired--;
    else if (!".,;:!?'*_~$".includes(url[end - 1])) break;
  }
  return url.slice(0, end);
}

const EMPHASIS = { 1: "em", 2: "strong" };

/** The items with their signs paired into `em`, `strong` and `del` (CommonMark's rules); a sign that pairs with none is text. */
function paired(items, s) {
  const out = [];
  const opens = []; // the signs that can still open, as places in `out`
  const floor = new Map(); // per kind of closing sign: no opener for it stands below this place in `opens`
  for (const it of items) {
    if (it.k !== "sign") {
      out.push(it);
      continue;
    }
    const kind = `${it.c}${it.open}${it.n % 3}`;
    const n0 = it.n;
    while (it.close && it.n > 0) {
      let k = opens.length - 1;
      for (; k >= (floor.get(kind) ?? 0); k--) {
        const o = out[opens[k]];
        if (o.c !== it.c) continue;
        if (it.c !== "~" && (o.close || it.open) && (o.n0 + n0) % 3 === 0 && (o.n0 % 3 !== 0 || n0 % 3 !== 0)) continue;
        break;
      }
      if (k < (floor.get(kind) ?? 0)) {
        floor.set(kind, opens.length);
        break;
      }
      const o = out[opens[k]];
      const use = o.n >= 2 && it.n >= 2 ? 2 : 1;
      const inner = nodesOf(out.splice(opens[k] + 1), s);
      if (inner.deep >= DEEP) {
        for (const x of inner.items) out.push(x);
        opens.length = k + 1;
        floor.set(kind, opens.length);
        break;
      }
      const a = o.b - use;
      o.b = a;
      o.n -= use;
      it.a += use;
      it.n -= use;
      opens.length = k + 1;
      if (o.n === 0) {
        out.pop();
        opens.pop();
      }
      out.push({ k: "node", node: { t: it.c === "~" ? "del" : EMPHASIS[use], c: inner.nodes, src: s.slice(a, it.a) }, deep: inner.deep + 1 });
      for (const [key, v] of floor) if (v > opens.length) floor.set(key, opens.length);
    }
    if (it.n === 0) continue;
    it.n0 = n0;
    if (it.open) opens.push(out.length);
    out.push(it);
  }
  return nodesOf(out, s);
}

/** Items as AST nodes, what is no node merged into text: `{nodes, items, deep}`. */
function nodesOf(items, s) {
  const nodes = [];
  let deep = 0;
  for (const it of items) {
    if (it.k === "node") {
      deep = Math.max(deep, it.deep);
      nodes.push(it.node);
      continue;
    }
    const v = it.k === "text" ? it.v : s.slice(it.a, it.b);
    const last = nodes[nodes.length - 1];
    if (last !== undefined && last.t === "text") last.v += v;
    else if (v !== "") nodes.push({ t: "text", v });
  }
  return { nodes, items, deep };
}

// ─── blocks ──────────────────────────────────────────────────────────────

const FENCE = /^(\s*)(?:(`{3,})([^`]*)|(~{3,})(.*))$/;
const HEADING = /^\s{0,3}(#{1,6})(?:\s+(.*))?$/;
const HR = /^\s{0,3}([-*_])(?:\s*\1){2,}\s*$/;
const QUOTE = /^\s{0,3}>\s?/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])(?:(\s+)(.*)|)$/;
const TASK = /^\[([ xX])\]\s+/;
const ENV = /^\\begin\{([a-zA-Z]+\*?)\}/;

const blank = (l) => l === undefined || l.trim() === "";
const indentOf = (l) => l.length - l.trimStart().length;

/** A table row's cells; `\|` is a bar inside one. */
function cells(l) {
  const row = l.trim().replace(/^\|/, "").replace(/\\\|/g, "\u0000").replace(/\|$/, "");
  return row.split("|").map((c) => c.replace(/\u0000/g, "|").trim());
}

const alignOf = (c) => (c.endsWith(":") ? (c.startsWith(":") ? "center" : "right") : c.startsWith(":") ? "left" : "");

/** What is known of a text whose blocks were read, by its blocks, for the same text once it is longer (`parseMarkdown`):
 *  `{src, keep, at, line, fence}` — the first `keep` blocks cannot change any more, and the one after them begins at line
 *  `line`, character `at`. `fence`, when that one is a code block still open: `{head, body, lines, at}`, its first line,
 *  the lines of it that are whole (null: none), how many, and where the one after them begins. */
const GROWS = new WeakMap();
/** A line that may open a formula of its own: what it is, is only known once its end or an empty line came. */
const OPENS_MATH = /^\s*(?:\$\$|\\\[|\\begin\{)/;

/**
 * The blocks of `src`. `was`: the blocks of this text as it was when it was shorter (a message being written); what cannot
 * have changed since is taken from them and not read again. Each keeps `src`, the lines it was read from, and `at`, the first of them
 * and the first past it: `heading` {level, c}, `para` {c}, `hr`, `quote` {c}, `code` {lang, v},
 * `math` {v, display}, `list` {ordered, start, items: [{task, c, src}]}, `table` {align, head, rows: [{cells, src}]}.
 */
export function parseMarkdown(src, was = []) {
  const known = GROWS.get(was);
  const on = known !== undefined && src.startsWith(known.src) ? known : { keep: 0, at: 0, line: 0, fence: null };
  const { fence } = on;
  const from = fence === null ? on.at : fence.at;
  const lines = (fence === null ? "" : `${fence.head}\n`).concat(src.slice(from)).replace(/\r\n?/g, "\n").split("\n");
  const base = on.line + (fence === null ? 0 : fence.lines);
  const got = blocks(lines, 0, base, was.slice(on.keep));
  if (fence !== null) got[0] = refilled(got[0], fence, lines, on.line, base);
  const ast = was.slice(0, on.keep).concat(got);
  GROWS.set(ast, settled(src, on, got, lines, base, from));
  return ast;
}

/** Code block `b`, read from its first line and what came since, with the lines of it that were whole before (`fence`). */
function refilled(b, fence, lines, line, base) {
  if (fence.body === null) return b;
  const n = b.at[1] - base;
  const own = n - 1 - (n > 1 && closes(lines[n - 1], fenceOf(fence.head)) ? 1 : 0);
  return { ...b, v: own === 0 ? fence.body : `${fence.body}\n${b.v}`, src: [fence.head, fence.body, ...lines.slice(1, n)].join("\n"), at: [line, b.at[1]] };
}

/**
 * What a longer text may take over from this reading (`GROWS`). A block begins at a place for good once its first line is
 * whole and nothing before it waits for more: an empty line stands before it, or no line from the last empty one on may
 * open a formula. `got`: the blocks read from `lines` (the first of them line `base` of the text, character `from`).
 */
function settled(src, on, got, lines, base, from) {
  const starts = (b) => b.at[0] - base;
  const holds = (at) => {
    for (let i = at; i >= 0 && (i === at || !blank(lines[i])); i--) if (OPENS_MATH.test(lines[i])) return blank(lines[at - 1]);
    return true;
  };
  let k = got.length - 1;
  // what a table begins at is known by the line under it
  const first = (b) => starts(b) + (tableAt(lines, starts(b)) ? 1 : 0);
  while (k > 0 && !(first(got[k]) < lines.length - 1 && holds(starts(got[k])))) k--;
  const b = got[k];
  // the first of them begins where this reading did, or past the empty lines there
  const moved = b !== undefined && starts(b) > 0;
  const at = moved ? lineAt(src, from, starts(b) - (on.fence === null ? 0 : 1)) : on.at;
  const last = lines[lines.length - 1];
  const f = k === got.length - 1 && b !== undefined && b.t === "code" && !src.endsWith("\r") ? fenceOf(b.src.slice(0, `${b.src}\n`.indexOf("\n"))) : null;
  // an open one runs to the text's end, and its last line may go on
  const open = f !== null && f.indent === 0 && b.at[1] - b.at[0] > 1 && b.at[1] - base === lines.length && !closes(last, f);
  const whole = open ? b.v.lastIndexOf("\n") : -1;
  return {
    src,
    keep: on.keep + Math.max(0, k),
    at,
    line: moved ? b.at[0] : on.line,
    fence: open ? { head: b.src.slice(0, b.src.indexOf("\n")), body: whole < 0 ? null : b.v.slice(0, whole), lines: b.at[1] - b.at[0] - 2, at: src.length - last.length } : null,
  };
}

/** Where the `n`th line after the one that begins at `i` begins. */
function lineAt(src, i, n) {
  const end = /\r\n?|\n/g;
  end.lastIndex = i;
  for (; n > 0; n--) end.exec(src);
  return end.lastIndex;
}

/** The blocks of `lines`, the first of them line `base` of the text; `was`: these blocks as they were read before. */
function blocks(lines, deep, base = 0, was = []) {
  const out = [];
  let i = 0;
  const push = (from, b) => {
    out.push({ ...b, src: lines.slice(from, i).join("\n"), at: [base + from, base + i] });
  };
  // the block read at this place before, when it was of this kind
  const old = (t) => {
    const b = was[out.length];
    return b !== undefined && b.t === t ? b : undefined;
  };
  if (deep > DEEP) {
    i = lines.length;
    push(0, { t: "para", c: [{ t: "text", v: lines.join("\n") }] });
    return out;
  }
  while (i < lines.length) {
    const line = lines[i];
    const from = i;
    if (blank(line)) {
      i++;
      continue;
    }
    const f = fenceOf(line);
    if (f !== null) {
      const body = [];
      i++;
      while (i < lines.length && !closes(lines[i], f)) body.push(lines[i++].slice(Math.min(f.indent, indentOf(lines[i - 1]))));
      if (i < lines.length) i++; // the closing fence; a fence not closed (yet) runs to the end
      push(from, f.lang === "math" ? { t: "math", v: body.join("\n"), display: true } : { t: "code", lang: f.lang, v: body.join("\n") });
      continue;
    }
    const h = HEADING.exec(line);
    if (h !== null) {
      i++;
      push(from, { t: "heading", level: h[1].length, c: parseInline(headingText(h[2] ?? "")) });
      continue;
    }
    if (HR.test(line)) {
      i++;
      push(from, { t: "hr" });
      continue;
    }
    if (QUOTE.test(line)) {
      const q = [];
      while (i < lines.length && QUOTE.test(lines[i])) q.push(lines[i++].replace(QUOTE, ""));
      push(from, { t: "quote", c: blocks(q, deep + 1, 0, old("quote")?.c) });
      continue;
    }
    if (ITEM.test(line)) {
      const r = list(lines, i, deep, old("list")?.items ?? []);
      i = r.next;
      push(from, r.block);
      continue;
    }
    const m = mathOf(lines, i);
    if (m !== null) {
      i = m.next;
      push(from, m.closed ? { t: "math", v: m.v, display: true } : { t: "para", c: [{ t: "text", v: lines.slice(from, i).join("\n") }] });
      continue;
    }
    if (tableAt(lines, i)) {
      const head = cells(line);
      const had = old("table");
      const read = had !== undefined && had.head.cells.length === head.length ? had.rows : [];
      const row = (l, same) => {
        if (same !== undefined && same.src === l) return same;
        const cs = cells(l).slice(0, head.length);
        while (cs.length < head.length) cs.push("");
        return { cells: cs.map(parseInline), src: l };
      };
      const align = cells(lines[i + 1]).map(alignOf);
      const rows = [];
      i += 2;
      while (i < lines.length && lines[i].includes("|")) rows.push(row(lines[i++], read[rows.length]));
      push(from, { t: "table", align, head: { ...row(line), src: lines.slice(from, from + 2).join("\n") }, rows });
      continue;
    }
    i++;
    while (i < lines.length && !blank(lines[i]) && !interrupts(lines, i)) i++;
    const text = lines.slice(from, i).join("\n");
    const same = old("para");
    push(from, { t: "para", c: same !== undefined && same.src === text && !asWritten(same) ? same.c : parseInline(text.trimEnd()) });
  }
  return out;
}

/** Whether paragraph `b` is its source and nothing else: so a formula still open is read too. */
const asWritten = (b) => b.c.length === 1 && b.c[0].v === b.src;

/** A line that ends the paragraph above it. */
function interrupts(lines, i) {
  const l = lines[i];
  const item = ITEM.exec(l);
  // a wrapped line that starts with a year and a full stop is no list: a numbered one starts at 1 here
  if (item !== null && item[3] !== undefined && item[4] !== "" && (!/\d/.test(item[2]) || parseInt(item[2], 10) === 1)) return true;
  return fenceOf(l) !== null || HEADING.test(l) || HR.test(l) || QUOTE.test(l) || tableAt(lines, i) || mathOf(lines, i)?.closed === true;
}

/** The opening fence a line is: its indent, its marks and its language. */
function fenceOf(line) {
  const m = FENCE.exec(line);
  if (m === null) return null;
  return { indent: m[1].length, marks: m[2] ?? m[4], lang: /^\s*([\w+#.-]*)/.exec(m[3] ?? m[5])[1].toLowerCase() };
}

function closes(line, f) {
  const l = line.trim();
  return l.startsWith(f.marks) && l === f.marks[0].repeat(l.length);
}

/** A heading's text without the closing `#`s it may have. */
function headingText(t) {
  const s = t.trim();
  let end = s.length;
  while (end > 0 && s[end - 1] === "#") end--;
  return end === s.length ? s : end === 0 || s[end - 1] === " " ? s.slice(0, end).trim() : s;
}

/** Whether a table's head stands at `i`: a row, and under it the line that says how each column stands. */
function tableAt(lines, i) {
  if (!lines[i].includes("|") || i + 1 >= lines.length || !lines[i + 1].includes("-")) return false;
  const under = cells(lines[i + 1]);
  return under.every((c) => /^:?-+:?$/.test(c)) && cells(lines[i]).length === under.length;
}

/** The most lines a formula on its own takes: past them its opening sign is text. */
const MATH_LINES = 200;

/**
 * The formula on lines of its own that opens at line `at`: `{closed, v, next}`; not `closed` when a
 * blank line or the end comes first. Null when the line opens none, or more text follows its end.
 */
function mathOf(lines, at) {
  const first = lines[at].trim();
  const env = ENV.exec(first);
  const [open, close] = first.startsWith("$$") ? ["$$", "$$"] : first.startsWith("\\[") ? ["\\[", "\\]"] : env !== null ? ["", `\\end{${env[1]}}`] : [null, null];
  if (open === null) return null;
  const body = [];
  for (let i = at; i < lines.length && i < at + MATH_LINES && !blank(lines[i]); i++) {
    const l = i === at ? first.slice(open.length) : lines[i];
    const end = l.indexOf(close);
    if (end >= 0) {
      if (l.slice(end + close.length).trim() !== "") return null;
      body.push(l.slice(0, open === "" ? end + close.length : end));
      const v = body.join("\n").trim();
      return v === "" ? null : { closed: true, v, next: i + 1 };
    }
    body.push(l);
  }
  return { closed: false, v: "", next: at + body.length };
}

/** A list starting at `at`: items at its indent; deeper lines belong to the item above. `was`: its items as they were read before. */
function list(lines, at, deep, was) {
  const first = ITEM.exec(lines[at]);
  const base = first[1].length;
  const numbered = (m) => /\d/.test(m[2]);
  const ordered = numbered(first);
  const items = [];
  let i = at;
  while (i < lines.length) {
    const m = ITEM.exec(lines[i]);
    if (m === null || m[1].length !== base || numbered(m) !== ordered || HR.test(lines[i])) break;
    const from = i;
    const inset = base + m[2].length + Math.min(4, (m[3] ?? " ").length);
    const text = m[4] ?? "";
    const task = TASK.exec(text);
    const body = [task === null ? text : text.slice(task[0].length)];
    i++;
    // the item's own continuation: deeper-indented lines (blank lines inside them included)
    while (i < lines.length) {
      const l = lines[i];
      if (blank(l)) {
        let j = i + 1;
        while (j < lines.length && blank(lines[j])) j++;
        if (j >= lines.length || indentOf(lines[j]) <= base) break;
        for (; i < j; i++) body.push("");
        continue;
      }
      if (indentOf(l) > base) {
        body.push(l.slice(Math.min(indentOf(l), inset)));
        i++;
        continue;
      }
      if (ITEM.test(l) || interrupts(lines, i)) break;
      body.push(l.trim()); // a lazy continuation of the item's paragraph
      i++;
    }
    const src = lines.slice(from, i).join("\n");
    const same = was[items.length];
    items.push(same !== undefined && same.src === src ? same : { ...(task === null ? {} : { task: task[1] !== " " }), c: blocks(body, deep + 1, 0, same?.c), src });
    let j = i;
    while (j < lines.length && blank(lines[j])) j++;
    const next = j > i && j < lines.length ? ITEM.exec(lines[j]) : null;
    if (next !== null && next[1].length === base && numbered(next) === ordered) i = j;
  }
  return { block: { t: "list", ordered, ...(ordered ? { start: parseInt(first[2], 10) } : {}), items }, next: i };
}

// ─── render ──────────────────────────────────────────────────────────────

/** The longest code block that is highlighted, in characters. */
const HIGHLIGHT_MAX = 50_000;

/** What a drawn element was read from: `{src, join}` — its text, and what stands between its children when only a part of it is copied; `whole` when it is copied only whole. */
const READ = new WeakMap();
/** What a drawn root holds: its blocks and the node of each, in order. */
const DRAWN = new WeakMap();
/** The nodes drawn in an element for the parts it is made of (blocks, a list's items, a table's rows), in order. */
const PARTS = new WeakMap();
/** A code block's `code` in its `pre`, and a table and its body in the box they scroll in. */
const CODE = new WeakMap();
const TABLE = new WeakMap();

/**
 * Draw `ast` into `root` (a new `div.md` when absent) and return it. Drawn again into the same
 * root, what did not change at its start keeps its nodes, and the first block that did is drawn on
 * from there where it can be: the items a list had, a quote's blocks, a table's rows, a code block's
 * tokens. A message being written draws its last words only. `hooks`, each optional:
 *
 *   dir     the folder a relative path is taken from
 *   open    called with the project path of a link to a file; absent: such a link is its text
 *   image   called with the `img` of a project's image and its path; absent: an image is its source
 *   code    called with the element of each code span
 *   path    called with an element and the file paths found in its text (`found_paths.js`, #1374): a `span` around
 *           one path in running text, a code span, or a code block (`pre`). What the hook adds there is marked with
 *           `unread`, so a copy gives the text as it was written. Absent: no path is looked for
 */
export function renderMarkdown(ast, doc, hooks, root = doc.createElement("div")) {
  const had = DRAWN.get(root);
  if (had === undefined) root.className = "md";
  const nodes = drawer(doc, hooks)(root, had === undefined ? [] : had.ast, ast);
  DRAWN.set(root, { ast, nodes });
  return root;
}

/** Whether `b` is drawn as `a` is. */
const same = (a, b) => a === b || (a.t === b.t && a.src === b.src && (a.t !== "para" || (a.c.length === b.c.length && a.c[0]?.v === b.c[0]?.v)));

/** Draws blocks into an element, over the ones it was drawn from, and returns their nodes: `(parent, was, now)`. */
function drawer(doc, hooks) {
  const el = (tag, parent, cls) => {
    const e = doc.createElement(tag);
    if (cls !== undefined) e.className = cls;
    parent.appendChild(e);
    return e;
  };
  const read = (e, src, join = "", whole = false) => {
    READ.set(e, { src, join, whole });
    return e;
  };
  const source = (src, parent) => {
    const e = el("span", parent, "md-src");
    e.textContent = src;
    return e;
  };
  const math = (x, parent) => {
    const e = el("span", parent, x.display ? "md-math md-block" : "md-math");
    const wrong = drawMath(x.v, x.display, e);
    if (wrong !== null) {
      e.className = `${e.className} md-wrong`;
      e.textContent = x.src;
      e.title = wrong;
    }
    // a formula drawn is copied whole, as it was written; one that is not drawn is its text
    return read(e, x.src, "", wrong === null);
  };
  const link = (x, parent) => {
    const kind = linkKind(x.href);
    const rel = kind === "file" && hooks.dir !== undefined ? resolveRel(hooks.dir, x.href) : null;
    if (kind === "web" || kind === "mail") {
      const a = el("a", parent);
      a.href = x.href;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      return a;
    }
    // a link that is not followed: its text
    if (kind !== "file") return el("span", parent);
    if (hooks.open === undefined) {
      const span = el("span", parent);
      span.title = x.href;
      return span;
    }
    const a = el("a", parent);
    a.dataset["path"] = rel ?? "";
    a.title = rel ?? x.href;
    a.addEventListener("click", (e) => {
      e.preventDefault();
      if (rel !== null) hooks.open(rel);
    });
    return a;
  };
  const image = (x, parent) => {
    if (hooks.image === undefined) return source(x.src, parent);
    const rel = linkKind(x.href) === "file" ? resolveRel(hooks.dir ?? "", x.href) : null;
    if (rel === null) {
      // a remote or unsafe image is never fetched for the text's author: its name instead
      const span = el("span", parent, "md-noimg");
      span.textContent = `[image: ${x.alt || x.href}]`;
      return span;
    }
    const img = el("img", parent);
    img.alt = x.alt;
    hooks.image(img, rel);
    return img;
  };
  // running text with the paths found in it each in a span of its own, handed to the hook
  const pathText = (v, parent) => {
    let at = 0;
    for (const f of foundPaths(v)) {
      if (f.start > at) parent.appendChild(doc.createTextNode(v.slice(at, f.start)));
      const span = el("span", parent, "md-path");
      span.appendChild(doc.createTextNode(v.slice(f.start, f.end)));
      hooks.path(span, [f]);
      at = f.end;
    }
    if (at < v.length || at === 0) parent.appendChild(doc.createTextNode(v.slice(at)));
  };
  const inline = (xs, parent, inLink = false) => {
    for (const x of xs) {
      switch (x.t) {
        case "text":
          if (hooks.path === undefined || inLink) parent.appendChild(doc.createTextNode(x.v));
          else pathText(x.v, parent);
          break;
        case "br":
          read(el("br", parent), x.src, "", true);
          break;
        case "em":
        case "strong":
        case "del":
          inline(x.c, read(el(x.t, parent), x.src), inLink);
          break;
        case "code": {
          const c = read(el("code", parent), x.src);
          c.textContent = x.v;
          hooks.code?.(c);
          if (hooks.path !== undefined && !inLink) {
            const found = codePaths(x.v);
            if (found.length > 0) hooks.path(c, found);
          }
          break;
        }
        case "math":
          math(x, parent);
          break;
        case "image":
          read(image(x, parent), x.src, "", true);
          break;
        case "link":
          inline(x.c, read(link(x, parent), x.src), true);
          break;
      }
    }
  };
  // `parent`, drawn from the parts `was`, holds `now`: the first ones that are the same stay, `grow` may take the next one
  // on as it stands (false: it cannot), and the rest is drawn
  const again = (parent, was, now, { same, grow, draw }) => {
    const nodes = PARTS.get(parent) ?? [];
    let k = 0;
    while (k < now.length && k < was.length && same(was[k], now[k])) k++;
    if (k < now.length && k < was.length && grow(nodes[k], was[k], now[k])) k++;
    for (const n of nodes.splice(k)) n.remove();
    for (const x of now.slice(k)) nodes.push(draw(x, parent));
    PARTS.set(parent, nodes);
    return nodes;
  };
  const inBlocks = { same, grow: (n, a, b) => a.t === b.t && grown(n, a, b), draw: (b, parent) => block(b, parent) };
  const inList = {
    same: (a, b) => a.src === b.src,
    grow: (li, a, b) => {
      if (a.task !== b.task) return false;
      again(read(li, b.src, "\n"), a.c, b.c, inBlocks);
      return true;
    },
    draw: (item, l) => {
      const li = read(el("li", l), item.src, "\n");
      if (item.task !== undefined) {
        li.className = "md-task";
        const box = el("input", li);
        box.type = "checkbox";
        box.checked = item.task;
        box.disabled = true;
      }
      again(li, [], item.c, inBlocks);
      return li;
    },
  };
  const inTable = (align) => ({ same: (a, b) => a.src === b.src, grow: () => false, draw: (r, body) => row(r, "td", align, body) });
  const rowsOf = (b) => b.rows.map((r) => r.src).join("\n");
  // node `n` of block `a` as block `b` of the same kind; false: it is to be drawn anew
  const grown = (n, a, b) => {
    switch (b.t) {
      case "code":
        // the paths found in a code block stand beside its text
        if (a.lang !== b.lang || hooks.path !== undefined) return false;
        coloured(b, CODE.get(n));
        read(n, b.src);
        return true;
      case "quote":
        again(read(n, b.src, "\n"), a.c, b.c, inBlocks);
        return true;
      case "list":
        if (a.ordered !== b.ordered || a.start !== b.start) return false;
        again(read(n, b.src, "\n"), a.items, b.items, inList);
        return true;
      case "table": {
        if (a.head.src !== b.head.src) return false;
        const { table, body } = TABLE.get(n);
        read(n, b.src, "\n");
        read(table, b.src, "\n");
        again(read(body, rowsOf(b), "\n"), a.rows, b.rows, inTable(b.align));
        return true;
      }
    }
    return false;
  };
  const coloured = (b, code) => {
    if (b.v.length > HIGHLIGHT_MAX) uncoloured(b.v, code);
    else highlightedOn(b.v, langNamed(b.lang), doc, code);
  };
  const row = (r, tag, align, parent) => {
    const tr = read(el("tr", parent), r.src, " | ");
    r.cells.forEach((c, k) => {
      const e = el(tag, tr);
      if (align[k]) e.dataset["align"] = align[k];
      inline(c, e);
    });
    return tr;
  };
  const block = (b, parent) => {
    switch (b.t) {
      case "heading": {
        const h = read(el(`h${b.level}`, parent), b.src);
        inline(b.c, h);
        return h;
      }
      case "para": {
        const p = read(el("p", parent), b.src);
        inline(b.c, p);
        return p;
      }
      case "hr":
        return read(el("hr", parent), b.src, "", true);
      case "code": {
        const pre = read(el("pre", parent), b.src);
        const code = el("code", pre);
        if (b.lang !== "") code.dataset["lang"] = b.lang;
        CODE.set(pre, code);
        coloured(b, code);
        if (hooks.path !== undefined) {
          const found = foundPaths(b.v);
          if (found.length > 0) hooks.path(pre, found);
        }
        return pre;
      }
      case "math":
        return math(b, parent);
      case "quote": {
        const q = read(el("blockquote", parent), b.src, "\n");
        again(q, [], b.c, inBlocks);
        return q;
      }
      case "list": {
        const l = read(el(b.ordered ? "ol" : "ul", parent), b.src, "\n");
        if (b.ordered && b.start !== 1) l.start = b.start;
        again(l, [], b.items, inList);
        return l;
      }
      case "table": {
        // a table wider than its place scrolls in this box
        const box = read(el("div", parent, "md-scroll"), b.src, "\n");
        const t = read(el("table", box), b.src, "\n");
        row(b.head, "th", b.align, el("thead", t));
        const body = read(el("tbody", t), rowsOf(b), "\n");
        again(body, [], b.rows, inTable(b.align));
        TABLE.set(box, { table: t, body });
        return box;
      }
    }
  };
  return (parent, was, now) => again(parent, was, now, inBlocks);
}

// ─── a copy of what is drawn ─────────────────────────────────────────────

/** `node` is the page's own (a button a hook put beside a path): no part of the text, so a copy leaves it out. */
export const unread = (node) => {
  READ.set(node, { src: "", join: "", whole: true, none: true });
  return node;
};

/** What `range` holds of `node`: `{v, all}` — the text, and whether that is all of it; null when it holds none, undefined when there is nothing to hold. */
function taken(node, range) {
  const known = READ.get(node);
  // the page's own node (`unread`): there is nothing of the text in it
  if (known?.none === true) return undefined;
  if (node.nodeType === 3) {
    if (node.length === 0) return undefined;
    if (!range.intersectsNode(node)) return null;
    const a = range.startContainer === node ? range.startOffset : 0;
    const b = range.endContainer === node ? range.endOffset : node.length;
    return b <= a ? null : { v: node.data.slice(a, b), all: a === 0 && b === node.length };
  }
  if (known?.whole === true) return range.intersectsNode(node) ? { v: known.src, all: true } : null;
  const parts = [];
  let all = true;
  for (const c of node.childNodes) {
    const t = taken(c, range);
    if (t === undefined) continue;
    if (t === null) {
      all = false;
      continue;
    }
    all &&= t.all;
    parts.push(t.v);
  }
  if (parts.length === 0) return all ? undefined : null;
  return { v: all && known !== undefined ? known.src : parts.join(known?.join ?? ""), all };
}

/**
 * The part of `src` that `range` holds of the message drawn from it in `root`, as it was written:
 * a part taken whole gives its source, a part of a paragraph the words taken. "" when it holds none.
 */
export function selectedSource(root, src, range) {
  const { ast, nodes } = DRAWN.get(root) ?? { ast: [], nodes: [] };
  const got = nodes.map((n) => taken(n, range));
  const first = got.findIndex((t) => t != null);
  if (first < 0) return "";
  const last = got.findLastIndex((t) => t != null);
  if (got.every((t) => t === undefined || t?.all === true)) return src;
  const lines = src.replace(/\r\n?/g, "\n").split("\n");
  const between = (a, b) => lines.slice(a, b).join("\n");
  if (first === last) return got[first].v;
  // the blocks between the first and the last one are taken whole, with the empty lines around them
  return `${got[first].v}\n${between(ast[first].at[1], ast[last].at[0])}${ast[first].at[1] < ast[last].at[0] ? "\n" : ""}${got[last].v}`;
}

/** The folder of a project file path (for `RenderHooks.dir`). */
export const dirOf = (path) => parentOf(path);
