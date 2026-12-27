// FILE PATHS IN A TEXT (#1374): where an agent's words name a file or a folder, so the page can put
// an Open button there. Pure: no DOM, no calls. What is found is only a candidate: the page asks its
// file list whether it is there (`ctx.page.stat`), and anything else stays plain text.
//
//   a full path        /work/plots/a.png, /work/out (at least two parts)
//   a relative path    plots/a.png (a folder part and a last part with an extension), ./notes.md,
//                      plots/out/ (a folder, said by its last slash)
//   with a line        /work/src/run.py:42, src/run.py:42:7
//   with spaces        only inside "…" or '…' on one line, or as the whole text of a code span
//
// A path starts at the start of the text or after a space, a quote, an opening bracket, a backtick
// or `=`. A web address, a part of a word (`and/or`), a fraction (`1/2`) and a lone `/` are none.
// One pass, linear in the text's length. No lookbehind (Safari before 16.4 does not parse it).

/** What may stand right before a path. */
const OPENERS = new Set([" ", "\t", "\n", "\r", '"', "'", "(", "[", "{", "<", "`", "="]);
const SPACE = new Set([" ", "\t", "\n", "\r"]);
/** Sentence punctuation and closing marks after a path: not a part of it. */
const TRAIL = /[.,;:!?)\]}>"'`]+$/;
const LINE = /:(\d+)(?::(\d+))?$/;
/** The extension a relative file path ends with. */
const EXT = /\.[A-Za-z][A-Za-z0-9]{0,7}$/;
/** A part of a relative path: letters, digits and the marks file names carry (a space only where the path is quoted). */
const PART = /^[\p{L}\p{N}._@+~-]+$/u;
const PART_SPACED = /^[\p{L}\p{N}._@+~-]([\p{L}\p{N}._@+~ -]*[\p{L}\p{N}._@+~-])?$/u;
/** A longer run of characters is no path. */
export const PATH_MAX = 1024;

/** `s` as a path: itself (less a last slash), or null when it has not the shape of one. `spaced`: spaces are allowed. */
export function pathShape(s, spaced = false) {
  if (s.length < 3 || s.length > PATH_MAX || s.includes("://") || s.includes("\\")) return null;
  if (!spaced && /\s/.test(s)) return null;
  const folder = s.endsWith("/");
  const p = folder ? s.slice(0, -1) : s;
  const abs = p.startsWith("/");
  const dot = p.startsWith("./");
  const parts = (abs ? p.slice(1) : dot ? p.slice(2) : p).split("/");
  if (parts.some((x) => x === "" || x === ".." || x === ".")) return null;
  if (abs) return parts.length >= 2 ? p : null;
  if (p.startsWith("~")) return null;
  if (!parts.every((x) => (spaced ? PART_SPACED : PART).test(x))) return null;
  if (parts.length < 2 && !dot) return null;
  return folder || dot || EXT.test(parts[parts.length - 1]) ? p : null;
}

/** `s` less its line (and column): `{path, line?, col?}`. */
function lineOf(s) {
  const m = LINE.exec(s);
  if (m === null) return { path: s };
  return { path: s.slice(0, m.index), line: parseInt(m[1], 10), ...(m[2] !== undefined ? { col: parseInt(m[2], 10) } : {}) };
}

/** `s` (the characters `start..` of a text) as one found path, or null. */
function found(s, start, spaced) {
  const { path, line, col } = lineOf(s);
  const p = pathShape(path, spaced);
  if (p === null) return null;
  return { start, end: start + s.length, path: p, ...(line !== undefined ? { line } : {}), ...(col !== undefined ? { col } : {}) };
}

/**
 * The paths in `text`, in order, none overlapping: `[{start, end, path, line?, col?}]`; `start..end`
 * is what was written (the line with it, quotes not). `meter.steps` counts the characters looked at.
 */
export function foundPaths(text, meter = null) {
  const out = [];
  const n = text.length;
  // where the run of non-space characters holding `i` ends, found once a run
  let runEnd = -1;
  // a quote with no closing one on its line: none is looked for again before that line's end
  const noClose = { '"': -1, "'": -1 };
  let i = 0;
  while (i < n) {
    const ch = text[i];
    if (meter !== null) meter.steps++;
    const opens = i === 0 || OPENERS.has(text[i - 1]);
    if (!opens || SPACE.has(ch)) {
      i++;
      continue;
    }
    // "…" or '…' on one line: a path with spaces
    if ((ch === '"' || ch === "'") && i >= noClose[ch]) {
      let c = i + 1;
      while (c < n && text[c] !== ch && text[c] !== "\n") c++;
      if (meter !== null) meter.steps += c - i;
      if (c < n && text[c] === ch) {
        const f = c - i - 1 <= PATH_MAX ? found(text.slice(i + 1, c), i + 1, true) : null;
        if (f !== null) {
          out.push(f);
          i = c + 1;
          continue;
        }
      } else noClose[ch] = c;
    }
    if (OPENERS.has(ch)) {
      i++;
      continue;
    }
    if (i >= runEnd) {
      runEnd = i;
      while (runEnd < n && !SPACE.has(text[runEnd])) runEnd++;
      if (meter !== null) meter.steps += runEnd - i;
    }
    if (runEnd - i <= PATH_MAX) {
      const token = text.slice(i, runEnd).replace(TRAIL, "");
      const f = found(token, i, false);
      if (f !== null) {
        out.push(f);
        i = f.end;
        continue;
      }
    }
    i++;
  }
  return out;
}

/** The paths of a code span's text: the whole of it as one path (spaces allowed), else the paths in it. */
export function codePaths(text) {
  const f = text === text.trim() ? found(text, 0, true) : null;
  return f !== null ? [f] : foundPaths(text);
}
