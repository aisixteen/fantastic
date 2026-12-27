import { readBytes } from "./file_bridge.js";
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

/** The bytes a picture has at most to be shown small on a card. */
export const PICTURE_MAX = 2 * 1024 * 1024;

/** The file `name` of `size` bytes is a picture a card shows small. */
export const isPicture = (name, size) => modeFor({ type: "file", name, size }) === "image" && size <= PICTURE_MAX;

/**
 * The service. `o`:
 *   view(dir)        the id of a folder view of project folder `dir` to read through (null: none)
 *   call(id, p)      one of that view's verbs, as the page's leg
 *   url(bytes, type) an object URL of the bytes
 *   revoke(url)      lets it go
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

  return async function picture(path) {
    const type = typeof path === "string" ? mimeOf(nameOf(path)) : null;
    if (type === null || type === "application/pdf") return null;
    const dir = parentOf(path);
    const asked = viewOf(dir);
    const id = await asked;
    let r = null;
    try {
      if (typeof id === "string") r = await readBytes({ call: (p) => o.call(id, p) }, path, PICTURE_MAX);
    } catch {
      r = null;
    }
    if (r === null || !r.ok) {
      if (views.get(dir) === asked) views.delete(dir);
      return null;
    }
    const url = o.url(r.bytes, type);
    let held = true;
    return {
      url,
      free: () => {
        if (held) o.revoke(url);
        held = false;
      },
    };
  };
}
