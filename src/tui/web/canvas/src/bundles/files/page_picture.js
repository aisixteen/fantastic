import { WatchHub, agentBridge, agentChanges, readBytes } from "./file_bridge.js";
import { nameOf, parentOf } from "./paths.js";
import { mimeOf, modeFor } from "../preview/preview_model.js";

// A SMALL PICTURE OF A FILE (#1374): the page service `ctx.page.picture(path)`. A chat's card of the
// files an answer names shows a picture file as a small picture. The bytes are read the way the
// page's preview reads a picture: `read_stream` through a file view of the canvas, here the folder
// view of the picture's folder (`o.view`: the one the canvas has, else one it makes and hides at
// once). Nothing is made smaller on the way: the whole file is read, so only a picture of at most
// `PICTURE_MAX` bytes is one, and the browser scales it.
//
//   picture(path) -> Promise<{url, free()} | null>     `path` is a project path, as `ctx.page.stat` answered it
//
// `url` is an object URL of the file's bytes; `free()` lets them go (the caller's to call when the
// picture leaves). Null: no picture type, over the bound, or it could not be read.
//
// KEPT WHILE THE FILE IS UNCHANGED (#1514): a picture that was read is watched from before its read, and the page keeps its
// bytes, so the card that comes into view again costs no read. A change of the file, or a socket that came back (what
// happened meanwhile was not heard), lets it go: the next ask reads the file. A file that cannot be watched is not kept,
// and neither is one whose folder view was deleted: its watch went with it.

/** The bytes a picture has at most to be shown small on a card. */
export const PICTURE_MAX = 2 * 1024 * 1024;

/** What the page keeps at most, in bytes and in pictures: past either, the ones asked for longest ago go first. */
export const KEPT_BYTES = 32 * 1024 * 1024;
export const KEPT_PICTURES = 64;

/** The file `name` of `size` bytes is a picture a card shows small. */
export const isPicture = (name, size) => modeFor({ type: "file", name, size }) === "image" && size <= PICTURE_MAX;

/**
 * The service. `o`:
 *   view(dir)        the id of a folder view of project folder `dir` to read through (null: none)
 *   call(id, p)      one of that view's verbs, as the page's leg
 *   url(bytes, type) an object URL of the bytes
 *   revoke(url)      lets it go
 *   on(id, fn)       the events of that view; returns its end
 *   onReconnect(fn)  fn() when the page's socket came back; returns its end
 *   gone(id)         that view is not on the canvas any more
 */
export function pagePicture(o) {
  // the view of each folder, asked once: again only after a read through it was refused
  const views = new Map();
  const viewOf = (dir) => {
    let p = views.get(dir);
    if (p === undefined) {
      p = Promise.resolve()
        .then(() => o.view(dir))
        .catch(() => null);
      views.set(dir, p);
    }
    return p;
  };

  // the pictures read, by path, in the order they were last asked for; each folder view's watches
  const kept = new Map();
  const hubs = new Map();
  const hubOf = (id) => {
    if (!hubs.has(id)) {
      const agent = { call: (p) => o.call(id, p), on: (fn) => o.on(id, fn) };
      hubs.set(id, new WatchHub(agentBridge(agent), agentChanges(agent), o.onReconnect));
    }
    return hubs.get(id);
  };
  const drop = (e) => {
    e.fresh = false;
    if (kept.get(e.path) === e) kept.delete(e.path);
    e.hub?.drop(e.path, e);
    e.hub = null;
    if (e.users === 0 && e.url !== null) o.revoke(e.url);
  };
  const trim = () => {
    let bytes = [...kept.values()].reduce((n, e) => n + e.size, 0);
    for (const e of [...kept.values()]) {
      if (bytes <= KEPT_BYTES && kept.size <= KEPT_PICTURES) return;
      bytes -= e.size;
      drop(e);
    }
  };
  const lend = (e) => {
    e.users += 1;
    let held = true;
    return {
      url: e.url,
      free: () => {
        if (!held) return;
        held = false;
        e.users -= 1;
        if (e.users === 0 && !e.fresh) o.revoke(e.url);
      },
    };
  };

  return async function picture(path) {
    const type = typeof path === "string" ? mimeOf(nameOf(path)) : null;
    if (type === null || type === "application/pdf") return null;
    const dir = parentOf(path);
    const had = kept.get(path);
    if (had !== undefined && o.gone(had.view)) {
      drop(had);
      // the first picture that finds the view gone forgets it; the folder's next view stays for the others
      if (hubs.delete(had.view)) views.delete(dir);
    } else if (had !== undefined) {
      kept.delete(path);
      kept.set(path, had);
      return lend(had);
    }
    const asked = viewOf(dir);
    const id = await asked;
    const e = { path, view: id, url: null, size: 0, users: 0, fresh: false, hub: null };
    if (typeof id === "string") {
      const hub = hubOf(id);
      e.fresh = true;
      e.hub = hub;
      await hub.hold(path, e, () => drop(e)).catch(() => ((e.fresh = false), (e.hub = null)));
    }
    let r = null;
    try {
      if (typeof id === "string") r = await readBytes({ call: (p) => o.call(id, p) }, path, PICTURE_MAX);
    } catch {
      r = null;
    }
    if (r === null || !r.ok) {
      if (views.get(dir) === asked) views.delete(dir);
      drop(e);
      return null;
    }
    e.url = o.url(r.bytes, type);
    e.size = r.bytes.length;
    const mine = lend(e);
    // asked for twice at once, the one kept first stays; one that changed while it was read is shown once and not kept
    if (e.fresh && kept.has(path)) drop(e);
    if (e.fresh) kept.set(path, e);
    trim();
    return mine;
  };
}
