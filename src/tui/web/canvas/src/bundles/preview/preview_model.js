import { extOf, human } from "../../../../../../lib/rust/crates/bundles/fantastic-file/src/file_head.mjs";

export { extOf, human };

// WHAT THE PREVIEWER SHOWS for a path, and where it is bound. Pure; no DOM.

/** A text file above this is shown a page of lines at a time. */
export const TEXT_MAX = 1024 * 1024;
/** Text above this is shown plain (no highlighting), with a note. */
export const HIGHLIGHT_MAX = 256 * 1024;
/** The lines of one `read` page of a large file. */
export const PAGE_LINES = 1000;

const IMAGES = ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif"];
const BINARIES = ["zip", "gz", "db", "sqlite", "wasm", "exe", "so", "dylib", "dll", "o", "a", "class", "jar", "woff", "woff2", "ttf", "mp3", "mp4", "mov"];

/** The mode for a path, from what the listing said of it. */
export function modeFor(s) {
  if (s.type === "dir") return "dir";
  const ext = extOf(s.name);
  const size = s.size !== undefined && s.size >= 0 ? s.size : 0; // -1: the bridge could not stat it
  // the canvas reads files as text through `read`: an image or a PDF is shown as its card
  if (IMAGES.includes(ext) || ext === "pdf" || BINARIES.includes(ext)) return "binary";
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

export function targetOf(b, selection) {
  return "pinned" in b ? b.pinned : selection;
}
