import { createHash } from "node:crypto";
import { norm, parentOf } from "../src/bundles/files/paths.js";

// AN IN-MEMORY FILE BRIDGE for the tree and previewer tests: the verbs the page
// calls (list, read, read_stream, watch_path,
// unwatch_path), answering as the real bridge does — refusals included. Holds
// are ONE set, as the real bridge's are for the one caller (`user`): an
// `unwatch_path` ends the hold whoever else wanted it, which is why the page
// counts holders itself.

export const versionOf = (text) => createHash("sha256").update(text).digest("hex").slice(0, 16);

export class FakeBridge {
  files = new Map();
  dirs = new Set([""]);
  binary = new Set();
  /** the most bytes of one `read_stream` reply, and a file's size said other than it is */
  chunk = 1 << 20;
  sizes = new Map();
  /** the paths held, as the bridge names them (`.` for the root) */
  watched = new Set();
  calls = [];
  listener = null;

  subscribe = (fn) => {
    this.listener = fn;
    return () => {
      this.listener = null;
    };
  };

  get subscribed() {
    return this.listener !== null;
  }

  // ─── the disk, as another process changes it ───────────────────────────

  put(path, text) {
    const p = norm(path);
    this.mkdirs(parentOf(p), true);
    const had = this.files.has(p);
    this.files.set(p, text);
    this.emit(p, had ? "modified" : "added");
  }

  mkdir(path) {
    const p = norm(path);
    this.mkdirs(p, true);
  }

  remove(path) {
    const p = norm(path);
    for (const f of [...this.files.keys()]) if (f === p || f.startsWith(`${p}/`)) this.files.delete(f);
    for (const d of [...this.dirs]) if (d !== "" && (d === p || d.startsWith(`${p}/`))) this.dirs.delete(d);
    this.emit(p, "deleted");
  }

  /** The folders down to `p`; each new one is reported to whoever watches its parent. */
  mkdirs(p, report) {
    const made = [];
    for (let d = p; d !== "" && !this.dirs.has(d); d = parentOf(d)) made.unshift(d);
    for (const d of made) {
      this.dirs.add(d);
      if (report) this.emit(d, "added");
    }
  }

  /** The bridge reports a path to whoever watches it or its folder. */
  emit(path, kind) {
    const hold = (x) => (x === "" ? "." : x);
    if (!this.watched.has(hold(path)) && !this.watched.has(hold(parentOf(path)))) return;
    this.listener?.({ type: "changed", path, kind });
  }

  // ─── the verbs ──────────────────────────────────────────────────────────

  async call(p) {
    this.calls.push(p);
    const verb = String(p["type"]);
    const path = norm(String(p["path"] ?? ""));
    const refuse = (error, reason, extra = {}) => ({ error, reason, ...extra });
    switch (verb) {
      case "list": {
        if (this.files.has(path)) return refuse(`list: path must be a directory; '${path}' is not one`, "bad_arg", { arg: "path" });
        if (!this.dirs.has(path)) return refuse(`path '${path}' does not exist`, "not_found", { path });
        const out = [];
        for (const d of this.dirs) if (d !== "" && parentOf(d) === path) out.push({ name: d.split("/").pop(), path: d, type: "dir" });
        for (const [f, text] of this.files) if (parentOf(f) === path) out.push({ name: f.split("/").pop(), path: f, type: "file", size: new TextEncoder().encode(text).length });
        return { path: p["path"], files: out };
      }
      case "read": {
        const text = this.files.get(path);
        if (text === undefined) return refuse(`file '${path}' not found`, "not_found", { path });
        if (this.binary.has(path)) return refuse("read: path must be a text file (this one is binary)", "bad_arg", { arg: "path" });
        const all = text.split("\n");
        if (all[all.length - 1] === "") all.pop();
        const off = Number(p["offset"] ?? 0);
        const limit = Number(p["limit"] ?? 200);
        const page = all.slice(off, off + limit);
        return { path, lines: page.map((t, i) => ({ n: off + i + 1, text: t })), total: all.length, eof: off + limit >= all.length, version: versionOf(text), newline: text.endsWith("\n") };
      }
      case "read_stream": {
        const text = this.files.get(path);
        if (text === undefined) return refuse(`file '${path}' not found`, "not_found", { path });
        const all = new TextEncoder().encode(text);
        const off = Number(p["offset"] ?? 0);
        const chunk = all.slice(off, off + Math.min(Number(p["length"]), this.chunk));
        return { path, offset: off, next_offset: off + chunk.length, eof: off + chunk.length >= all.length, size: this.sizes.get(path) ?? all.length, bytes: chunk };
      }
      case "watch_path": {
        if (!this.dirs.has(path) && !this.dirs.has(parentOf(path))) return refuse(`watch_path: no directory '${parentOf(path)}' to watch '${path}' in`, "not_found", { path });
        this.watched.add(path === "" ? "." : path);
        return { watching: path === "" ? "." : path, paths: [...this.watched].sort() };
      }
      case "unwatch_path": {
        this.watched.delete(path === "" ? "." : path);
        return { watching: false, paths: [...this.watched].sort() };
      }
    }
    return refuse(`unknown verb '${verb}'`, "unhandled", { verb });
  }
}

/** Let the hub's microtask and the controllers' async chains settle. */
export const settle = async () => {
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));
};
