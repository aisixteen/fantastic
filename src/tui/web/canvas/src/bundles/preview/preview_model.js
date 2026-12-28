import { extOf, human } from "@fantastic/file_head.mjs";

export { extOf, human };

// WHAT THE PREVIEWER SHOWS for a path, and where it is bound. Pure; no DOM.

/** A picture or a PDF above this is shown as its card. */
export const IMAGE_MAX = 16 * 1024 * 1024;
export const PDF_MAX = 32 * 1024 * 1024;
/** A text file above this is shown a page of lines at a time. */
export const TEXT_MAX = 1024 * 1024;
/** Text above this is shown plain (no highlighting), with a note. */
export const HIGHLIGHT_MAX = 256 * 1024;
/** The lines of one `read` page of a large file. */
export const PAGE_LINES = 1000;

/** WHERE A LINE IS SHOWN (#1374): line `line` (from 1) of a text of `total` lines, as the page of `size` lines that holds it
 *  and its row there (from 0). A line past the end is the last one. */
export function placeOfLine(line, total, size = Infinity) {
  const i = Math.max(1, Math.min(line, total)) - 1;
  return { page: Math.floor(i / size), row: i % size };
}

/** The lines a text is drawn as (one more after its last newline). */
export const rowsOf = (text) => text.split("\n").length;

/** How far the box of a text `height` px high scrolls to have row `row` of its `rows` in the middle of the `seen` px it
 *  shows. Near the text's start or end the browser stops at that end. */
export const scrollTopOf = ({ row, rows }, height, seen) => ((row + 0.5) * height) / rows - seen / 2;

/** The media type a picture or a PDF is drawn as, by its extension. */
const MIME = {
  png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp",
  svg: "image/svg+xml", bmp: "image/bmp", ico: "image/x-icon", avif: "image/avif", pdf: "application/pdf",
};
export const mimeOf = (name) => MIME[extOf(name)] ?? null;
const BINARIES = ["zip", "gz", "db", "sqlite", "wasm", "exe", "so", "dylib", "dll", "o", "a", "class", "jar", "woff", "woff2", "ttf", "mp3", "mp4", "mov"];

/** The mode for a path, from what the listing said of it. */
export function modeFor(s) {
  if (s.type === "dir") return "dir";
  const ext = extOf(s.name);
  const size = s.size !== undefined && s.size >= 0 ? s.size : 0; // -1: the bridge could not stat it
  if (ext === "pdf") return size <= PDF_MAX ? "pdf" : "binary";
  if (ext in MIME) return size <= IMAGE_MAX ? "image" : "binary";
  if (BINARIES.includes(ext)) return "binary";
  if (size > TEXT_MAX) return "large";
  if (ext === "md" || ext === "markdown") return "markdown";
  return "text";
}

/** A reply that refuses: carries an `error`. */
export const refused = (r) =>
  r !== null && typeof r === "object" && typeof r["error"] === "string";

/** The mode once `read` has answered: the bridge refuses a binary or non-utf-8
 *  file as `bad_arg` on `path` → binary; any other
 *  refusal is an error, said verbatim. */
export function refine(mode, reply) {
  if (!refused(reply)) return { mode };
  if ((mode === "text" || mode === "markdown") && reply["reason"] === "bad_arg" && reply["arg"] === "path") return { mode: "binary" };
  return { mode: "error", error: String(reply["error"]) };
}

/** How far a pinch takes a picture or a PDF, in times the size it opens at: each down to a quarter (#1399). */
const ZOOM = { image: [0.25, 32], pdf: [0.25, 5] };

/** The zoom of a `mode` (image or pdf) taken `by` times from `zoom`. */
export const zoomed = (mode, zoom, by) => Math.max(ZOOM[mode][0], Math.min(ZOOM[mode][1], zoom * by));

/** The style of a picture the page's style fits to `width` by `height`, drawn `zoom` times as large: none at the fitted size.
 *  Zoomed, it is given both sides, in the fitted size's ratio, and fills that box (`object-fit: fill`): fitted into it again
 *  (`contain`, the style's), WebKit draws a large picture stretched once it is zoomed far in (#1398). */
export const imageStyle = (width, height, zoom) =>
  zoom === 1 ? "" : `width: ${width * zoom}px; height: ${height * zoom}px; max-width: none; max-height: none; object-fit: fill`;

/** The times one `wheel` event of a pinch asks for (its `deltaY` is 100 times a logarithm; a mouse's notch, far larger, is held to a quarter). */
export const wheelBy = (deltaY) => Math.max(0.75, Math.min(1.25, Math.exp(-deltaY / 100)));

export function targetOf(b, selection) {
  return "pinned" in b ? b.pinned : selection;
}
