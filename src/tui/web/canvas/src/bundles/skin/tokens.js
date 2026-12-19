import { SKIN_SCHEMA, cssName } from "./schema.js";

// A SKIN'S TOKENS — the reader and compiler of a W3C Design Tokens Format
// Module 2025.10 document (https://www.designtokens.org/tr/2025.10/format/), a
// STRICT SUBSET of it: what this canvas does not support is refused by name,
// never silently ignored. Pure: no DOM, so node's tests run it as the page does.
//
//   parseTokens(doc)        → every token, its type and its resolved value
//   compileSkin(doc)        → the skin the page installs: its CSS custom
//                             properties, its resolved values, its backdrop
//
// Every refusal is the kernel's shape: {error: "skin: <path> — <why>",
// reason: "bad_arg", arg: "tokens", path}.

/** The DTCG types this canvas reads. */
export const SUPPORTED_TYPES = ["color", "dimension", "duration", "cubicBezier", "fontFamily", "fontWeight", "number", "shadow"];
/** The DTCG types it refuses, by name. */
export const REFUSED_TYPES = ["strokeStyle", "border", "transition", "gradient", "typography"];

/** The spec's fontWeight aliases (Format §8.4), mapped to their numbers. */
const FONT_WEIGHTS = {
  thin: 100, hairline: 100,
  "extra-light": 200, "ultra-light": 200,
  light: 300,
  normal: 400, regular: 400, book: 400,
  medium: 500,
  "semi-bold": 600, "demi-bold": 600,
  bold: 700,
  "extra-bold": 800, "ultra-bold": 800,
  black: 900, heavy: 900,
  "extra-black": 950, "ultra-black": 950,
};

/** A name this schema accepts: it becomes part of a CSS property name. */
const NAME = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const ALIAS = /^\{([^{}]+)\}$/;
const HEX6 = /^#[0-9a-fA-F]{6}$/;
const TOKEN_KEYS = new Set(["$value", "$type", "$description", "$extensions", "$deprecated"]);
const GROUP_KEYS = new Set(["$type", "$description", "$extensions", "$deprecated"]);
const REFUSED_KEYS = {
  $ref: "$ref (JSON Pointer references) is not supported in this canvas — use a curly-brace alias",
  $extends: "$extends (group inheritance) is not supported in this canvas — merge over a base skin instead",
  $root: "$root (a group's root token) is not supported in this canvas",
};

const isDict = (v) => typeof v === "object" && v !== null && !Array.isArray(v);

class Refusal extends Error {
  path;
  why;
  constructor(path, why) {
    super(why);
    this.path = path;
    this.why = why;
  }
}
const refuse = (path, why) => {
  throw new Refusal(path, why);
};
const asError = (e) => {
  if (e instanceof Refusal) {
    const where = e.path === "" ? "(root)" : e.path;
    return { ok: false, error: `skin: ${where} — ${e.why}`, reason: "bad_arg", arg: "tokens", path: where };
  }
  throw e;
};

// ─── parse ────────────────────────────────────────────────────────────────

/** Read a token document: its groups, tokens, inherited `$type`s and aliases,
 *  every value checked against its type. */
export function parseTokens(doc) {
  try {
    return parse(doc);
  } catch (e) {
    return asError(e);
  }
}

function parse(doc) {
  if (!isDict(doc)) refuse("", "a token document is a JSON object");
  const root = doc;
  const backdrop = backdropOf(root);
  const raws = new Map();
  const groups = new Set([""]);
  walk(root, "", null, raws, groups);
  const tokens = new Map();
  const resolving = [];
  const resolve = (path) => {
    const done = tokens.get(path);
    if (done !== undefined) return done;
    const raw = raws.get(path);
    const at = resolving.indexOf(path);
    if (at >= 0) refuse(path, `an alias cycle: ${[...resolving.slice(at), path].join(" → ")}`);
    resolving.push(path);
    let tok;
    const alias = aliasOf(raw.value);
    if (alias !== null) {
      const target = targetOf(path, alias, raws, groups);
      const t = resolve(target);
      if (raw.type !== null && raw.type !== t.type) refuse(path, `its $type is ${raw.type}, but its alias {${target}} is a ${t.type}`);
      tok = t;
    } else {
      if (raw.type === null) refuse(path, "a token needs a $type (its own, or inherited from a group)");
      tok = { type: raw.type, value: valueOf(path, raw.type, raw.value, (a) => resolve(targetOf(path, a, raws, groups))) };
    }
    resolving.pop();
    tokens.set(path, tok);
    return tok;
  };
  for (const path of raws.keys()) resolve(path);
  return { ok: true, tokens, backdrop };
}

function backdropOf(root) {
  const ext = root["$extensions"];
  const f = isDict(ext) ? ext["fantastic"] : undefined;
  if (!isDict(f)) refuse("", 'the document needs "$extensions": {"fantastic": {"backdrop": "web" | "native"}}');
  const b = f["backdrop"];
  if (b !== "web" && b !== "native") refuse("$extensions.fantastic.backdrop", 'backdrop is "web" or "native"');
  return b;
}

function checkType(path, t) {
  if (typeof t !== "string") return refuse(path, "$type is a string");
  if (REFUSED_TYPES.includes(t)) return refuse(path, `$type ${t} is not supported in this canvas (supported: ${SUPPORTED_TYPES.join(", ")})`);
  if (!SUPPORTED_TYPES.includes(t)) return refuse(path, `unknown $type ${JSON.stringify(t)} (supported: ${SUPPORTED_TYPES.join(", ")})`);
  return t;
}

function walk(node, path, inherited, raws, groups) {
  for (const k of Object.keys(node)) if (REFUSED_KEYS[k] !== undefined) refuse(path, REFUSED_KEYS[k]);
  const own = node["$type"] !== undefined ? checkType(path, node["$type"]) : null;
  if ("$value" in node) {
    const children = Object.keys(node).filter((k) => !k.startsWith("$"));
    if (children.length > 0) refuse(path, `a token holds $value and so cannot hold children (${children.join(", ")})`);
    for (const k of Object.keys(node)) if (!TOKEN_KEYS.has(k)) refuse(path, `unknown token property ${k}`);
    if (path === "") refuse("", "the document root is a group, not a token");
    raws.set(path, { type: own ?? inherited, value: node["$value"] });
    return;
  }
  const inPalette = path === "palette" || path.startsWith("palette.");
  for (const [k, v] of Object.entries(node)) {
    if (k.startsWith("$")) {
      if (!GROUP_KEYS.has(k)) refuse(path, `unknown group property ${k}`);
      continue;
    }
    const child = path === "" ? k : `${path}.${k}`;
    if (/[{}.]/.test(k)) refuse(child, "a name must not contain { } or .");
    if (!inPalette && !NAME.test(k)) refuse(child, "a name is lowercase letters and digits, words joined by - (it becomes a CSS property name)");
    if (!isDict(v)) refuse(child, "is neither a token (an object with $value) nor a group (an object)");
    groups.add(child);
    walk(v, child, own ?? inherited, raws, groups);
    if (raws.has(child)) groups.delete(child);
  }
}

const aliasOf = (v) => {
  if (typeof v !== "string") return null;
  const m = ALIAS.exec(v);
  return m === null ? null : m[1];
};

function targetOf(path, target, raws, groups) {
  if (raws.has(target)) return target;
  if (groups.has(target)) return refuse(path, `the alias {${target}} names a group, not a token`);
  return refuse(path, `the alias {${target}} names no token`);
}

// ─── values ───────────────────────────────────────────────────────────────

const num = (v) => typeof v === "number" && Number.isFinite(v);
const in01 = (v) => num(v) && v >= 0 && v <= 1;
const hex2 = (n) => n.toString(16).padStart(2, "0");

function valueOf(path, type, v, alias) {
  switch (type) {
    case "color":
      return colorOf(path, v);
    case "dimension":
      return measureOf(path, v, ["px", "rem"], "dimension");
    case "duration":
      return measureOf(path, v, ["ms", "s"], "duration");
    case "cubicBezier": {
      if (!Array.isArray(v) || v.length !== 4 || !v.every(num)) return refuse(path, "a cubicBezier is four numbers [x1, y1, x2, y2]");
      if (!in01(v[0]) || !in01(v[2])) return refuse(path, "a cubicBezier's x1 and x2 are in [0, 1]");
      return [...(v)];
    }
    case "fontFamily": {
      if (typeof v === "string" && v.trim() !== "") return [v];
      if (Array.isArray(v) && v.length > 0 && v.every((x) => typeof x === "string" && x.trim() !== "")) return [...(v)];
      return refuse(path, "a fontFamily is a name or a non-empty array of names");
    }
    case "fontWeight": {
      if (typeof v === "string" && FONT_WEIGHTS[v] !== undefined) return FONT_WEIGHTS[v];
      if (num(v) && v >= 1 && v <= 1000) return v;
      return refuse(path, `a fontWeight is a number in [1, 1000] or one of ${Object.keys(FONT_WEIGHTS).join(", ")}`);
    }
    case "number":
      if (!num(v)) return refuse(path, "a number token's $value is a JSON number");
      return v;
    case "shadow": {
      const layers = Array.isArray(v) ? v : [v];
      if (layers.length === 0) return refuse(path, "a shadow is an object or a non-empty array of objects");
      return layers.map((l, i) => shadowOf(layers.length > 1 ? `${path}[${i}]` : path, l, alias));
    }
  }
}

function colorOf(path, v) {
  if (v === "none") return refuse(path, "the none keyword is not supported in this canvas — give alpha 0");
  if (!isDict(v)) return refuse(path, 'a color is {colorSpace: "srgb", components: [r, g, b], alpha?, hex?}');
  if (v["colorSpace"] !== "srgb") return refuse(path, `colorSpace ${JSON.stringify(v["colorSpace"])} — only srgb in this canvas`);
  const c = v["components"];
  if (!Array.isArray(c) || c.length !== 3 || !c.every(in01)) return refuse(path, "components must be three numbers in [0, 1]");
  const alpha = v["alpha"] === undefined ? 1 : v["alpha"];
  if (!in01(alpha)) return refuse(path, "alpha must be a number in [0, 1]");
  const bytes = c.map((x) => Math.round(x * 255));
  const hex = `#${bytes.map(hex2).join("")}`;
  if (v["hex"] !== undefined) {
    if (typeof v["hex"] !== "string" || !HEX6.test(v["hex"])) return refuse(path, "hex, when given, is 6-digit CSS hex (#rrggbb)");
    if (v["hex"].toLowerCase() !== hex) return refuse(path, `hex ${v["hex"]} does not match the components (${hex})`);
  }
  for (const k of Object.keys(v)) if (!["colorSpace", "components", "alpha", "hex"].includes(k)) return refuse(path, `unknown color member ${k}`);
  const css = alpha === 1 ? `rgb(${bytes.join(" ")})` : `rgb(${bytes.join(" ")} / ${alpha})`;
  return { hex, alpha, css, components: [...(c)]};
}

function measureOf(path, v, units, what) {
  if (!isDict(v) || !num(v["value"]) || typeof v["unit"] !== "string") return refuse(path, `a ${what} is {value: number, unit: ${units.join(" | ")}}`);
  if (!units.includes(v["unit"])) return refuse(path, `a ${what}'s unit is ${units.join(" or ")}, not ${JSON.stringify(v["unit"])}`);
  return { value: v["value"], unit: v["unit"] };
}

function shadowOf(path, v, alias) {
  if (!isDict(v)) return refuse(path, "a shadow layer is {color, offsetX, offsetY, blur, spread, inset?}");
  // a member may be an alias of its type
  const member = (k, type, read) => {
    const p = `${path}.${k}`;
    if (v[k] === undefined) return refuse(p, `a shadow layer needs ${k}`);
    const a = aliasOf(v[k]);
    if (a === null) return read(p, v[k]);
    const t = alias(a);
    if (t.type !== type) return refuse(p, `the alias {${a}} is a ${t.type}, not a ${type}`);
    return t.value;
  };
  const dim = (p, x) => measureOf(p, x, ["px", "rem"], "dimension");
  if (v["inset"] !== undefined && typeof v["inset"] !== "boolean") return refuse(`${path}.inset`, "inset is a boolean");
  for (const k of Object.keys(v)) if (!["color", "offsetX", "offsetY", "blur", "spread", "inset"].includes(k)) return refuse(path, `unknown shadow member ${k}`);
  return {
    color: member("color", "color", colorOf),
    offsetX: member("offsetX", "dimension", dim),
    offsetY: member("offsetY", "dimension", dim),
    blur: member("blur", "dimension", dim),
    spread: member("spread", "dimension", dim),
    inset: v["inset"] === true,
  };
}

// ─── compile ──────────────────────────────────────────────────────────────

/** A font name, quoted only when it holds a character outside [A-Za-z0-9-]
 *  (WebKit honours `-apple-system` only unquoted). */
const fontName = (n) => (/^[A-Za-z0-9-]+$/.test(n) ? n : `"${n.replace(/(["\\])/g, "\\$1")}"`);
const measure = (m) => `${m.value}${m.unit}`;

/** A resolved value's CSS text. */
export function cssOf(t) {
  switch (t.type) {
    case "color":
      return t.value.css;
    case "dimension":
    case "duration":
      return measure(t.value);
    case "cubicBezier":
      return `cubic-bezier(${t.value.join(", ")})`;
    case "fontFamily":
      return t.value.map(fontName).join(", ");
    case "fontWeight":
    case "number":
      return String(t.value);
    case "shadow":
      return (t.value)
        .map((l) => `${l.inset ? "inset " : ""}${measure(l.offsetX)} ${measure(l.offsetY)} ${measure(l.blur)} ${measure(l.spread)} ${l.color.css}`)
        .join(", ");
  }
}

/** Compile a token document into the skin the page installs, checked against
 *  the schema the canvas reads. */
export function compileSkin(doc, schema = SKIN_SCHEMA) {
  const parsed = parseTokens(doc);
  if (!parsed.ok) return parsed;
  try {
    const { tokens, backdrop } = parsed;
    // two paths, one CSS name
    const names = new Map();
    for (const path of tokens.keys()) {
      if (path === "palette" || path.startsWith("palette.")) continue;
      const n = cssName(path);
      const was = names.get(n);
      if (was !== undefined) refuse(path, `${path} and ${was} are both ${n}`);
      names.set(n, path);
    }
    const known = new Set(schema.map((t) => t.path));
    for (const path of tokens.keys()) {
      if (path === "palette" || path.startsWith("palette.")) continue;
      if (!known.has(path)) refuse(path, `not a token this canvas reads: ${path} (palette.* holds free alias targets)`);
    }
    const css = new Map();
    const values = new Map();
    for (const s of schema) {
      const t = tokens.get(s.path);
      if (t === undefined) refuse(s.path, `missing: the canvas reads ${s.path} (a ${s.type})`);
      if (t.type !== s.type) refuse(s.path, `is a ${t.type}; the canvas reads it as a ${s.type}`);
      if (s.opaque === true && t.value.alpha !== 1) refuse(s.path, "is mixed with tint(), so its alpha must be 1");
      css.set(s.path, cssOf(t));
      values.set(s.path, t.value);
    }
    const text = `:root {\n${[...css].map(([p, v]) => `  ${cssName(p)}: ${v};\n`).join("")}}\n`;
    return { ok: true, skin: { backdrop, css, values, text } };
  } catch (e) {
    return asError(e);
  }
}

/** A colour as xterm takes it: `#rrggbb` at alpha 1, else `#rrggbbaa`. */
export const xtermColor = (c) => (c.alpha === 1 ? c.hex : `${c.hex}${hex2(Math.round(c.alpha * 255))}`);
