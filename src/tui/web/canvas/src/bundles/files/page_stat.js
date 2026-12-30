import { isPicture } from "./page_picture.js";
import { inRoot, nameOf, norm, parentOf, wire } from "./paths.js";

// IS A PATH THERE (#1374): the page service `ctx.page.stat(paths)`. A renderer that found a path in
// a text (a chat, in an agent's answer) asks the page whether the page's own file list names it.
// The answer comes from what the page holds already: the agents list's `reflect` (the folder its
// file agent serves, `files_root`, and that agent, `files_id`) and the list's own `list` of a folder,
// asked by the page's leg. No file is read. A path the listing does not name is `null`: so is one
// outside the folder, and every path where the page has no list to ask. A page that draws no list at all
// (`lists`: false, #1366) asks the file agent the canvas makes its views on: its `reflect` names the folder, its
// `list` the entries.
//
//   stat(paths) -> Promise<[{path, size, dir, picture} | null]>     one entry per path given, in order
//
// `path` in the answer is the project path (relative to the list's folder, "" the folder itself);
// `picture`: a picture file small enough to be shown small on a card (`ctx.page.picture`).
// A full path under the folder loses that prefix; any other full path is `null` and is never asked
// for. A path with no leading slash is taken from the folder. One `list` per distinct folder; a
// folder asked for while its listing is on the way is asked once.

/** The folders one call asks at most; the paths past them are `null`. */
export const STAT_FOLDERS = 64;

const refusedReply = (r) => r === null || typeof r !== "object" || typeof r["error"] === "string";

/** The project path of `p` as written, under the folder `root` (an absolute path): null when it is outside it. */
export function projectPath(p, root) {
  if (typeof p !== "string" || p === "" || p.includes("\\")) return null;
  let rel = p;
  if (p.startsWith("/")) {
    const base = root.replace(/\/+$/, "");
    if (base === "" || !base.startsWith("/")) return null;
    if (p === base || p === `${base}/`) return "";
    if (!p.startsWith(`${base}/`)) return null;
    rel = p.slice(base.length + 1);
  }
  if (!inRoot(rel) || rel.split("/").includes("..")) return null;
  return norm(rel);
}

/**
 * The service. `o`:
 *   list()        the agents list's id, or a promise of it for one that is not ready yet (null: this page has none)
 *   reflect(id)   that agent's plain reflect
 *   call(id, p)   one of its verbs, as the page's leg
 *   lists         false: this page has no agents list at all, the file agent itself is asked
 *   filesId()     the file agent the canvas makes its views on (its presets' `records.file.bridge`)
 */
export function pageStat(o) {
  // what is on the way: the folder read, and each folder's listing
  let rooting = null;
  const listing = new Map();

  /** The list and the folder it serves: null when there is none to ask, or the canvas's views are another file agent's. */
  const readWhere = async () => {
    try {
      if (o.lists === false) {
        const id = await o.filesId();
        const root = typeof id === "string" ? (await o.reflect(id))?.["root"] : undefined;
        return typeof root === "string" && root.startsWith("/") ? { list: id, root } : null;
      }
      const list = await o.list();
      if (list === null) return null;
      const [r, canvasFiles] = await Promise.all([o.reflect(list), o.filesId()]);
      if (refusedReply(r)) return null;
      const id = r["files_id"];
      const root = r["files_root"];
      if (typeof id !== "string" || id === "" || typeof root !== "string" || !root.startsWith("/") || id !== canvasFiles) return null;
      return { list, root };
    } catch {
      return null;
    }
  };
  const where = () => {
    if (rooting === null) {
      const p = readWhere().finally(() => {
        if (rooting === p) rooting = null;
      });
      rooting = p;
    }
    return rooting;
  };

  /** The entries of folder `dir` by name (null: the listing was refused, or the folder is not there). */
  const readEntries = async (list, dir) => {
    try {
      const r = await o.call(list, { type: "list", path: wire(dir) });
      if (refusedReply(r) || !Array.isArray(r["files"])) return null;
      return new Map(r["files"].filter((f) => f !== null && typeof f === "object" && typeof f["name"] === "string").map((f) => [f["name"], f]));
    } catch {
      return null;
    }
  };
  const entries = (list, dir) => {
    let p = listing.get(dir);
    if (p === undefined) {
      p = readEntries(list, dir).finally(() => {
        if (listing.get(dir) === p) listing.delete(dir);
      });
      listing.set(dir, p);
    }
    return p;
  };

  return async function stat(paths) {
    const none = paths.map(() => null);
    const at = await where();
    if (at === null) return none;
    const rels = paths.map((p) => projectPath(p, at.root));
    // the folders asked, each once, in the order of the paths; past the bound none is asked
    const asked = new Map();
    for (const rel of rels) {
      if (rel === null || rel === "") continue;
      const dir = parentOf(rel);
      if (!asked.has(dir) && asked.size < STAT_FOLDERS) asked.set(dir, entries(at.list, dir));
    }
    const got = new Map(await Promise.all([...asked].map(async ([dir, p]) => [dir, await p])));
    return rels.map((rel) => {
      if (rel === null) return null;
      if (rel === "") return { path: "", size: 0, dir: true, picture: false };
      const f = got.get(parentOf(rel))?.get(nameOf(rel));
      if (f === undefined) return null;
      const dir = f["type"] === "dir";
      const size = !dir && typeof f["size"] === "number" && f["size"] >= 0 ? f["size"] : 0;
      // a file whose size the listing could not say is no picture for a card
      return { path: rel, size, dir, picture: !dir && typeof f["size"] === "number" && f["size"] >= 0 && isPicture(nameOf(rel), size) };
    });
  };
}
