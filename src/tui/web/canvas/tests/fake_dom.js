// A SMALL DOM FOR THE SMALL VIEWS' UNITS (`client/agent_view.js`): elements with attributes, children and listeners,
// as much as `el` and `settle` use. `drawn(mount, ctx)` mounts a renderer in it. No layout, no style, no parsing.

class Text {
  nodeType = 3;
  nodeName = "#text";
  parentNode = null;
  constructor(data) {
    this.data = data;
  }
  get textContent() {
    return this.data;
  }
  remove() {
    this.parentNode?.drop(this);
  }
}

export class El {
  nodeType = 1;
  parentNode = null;
  childNodes = [];
  attrs = new Map();
  listeners = {};
  innerHTML = "";
  constructor(tag) {
    this.nodeName = tag.toUpperCase();
  }
  getAttribute(k) {
    return this.attrs.get(k) ?? null;
  }
  hasAttribute(k) {
    return this.attrs.has(k);
  }
  setAttribute(k, v) {
    this.attrs.set(k, String(v));
  }
  removeAttribute(k) {
    this.attrs.delete(k);
  }
  getAttributeNames() {
    return [...this.attrs.keys()];
  }
  drop(n) {
    this.childNodes = this.childNodes.filter((c) => c !== n);
    n.parentNode = null;
  }
  insertBefore(n, at) {
    n.parentNode?.drop(n);
    const i = at === null ? this.childNodes.length : this.childNodes.indexOf(at);
    this.childNodes.splice(i, 0, n);
    n.parentNode = this;
    return n;
  }
  appendChild(n) {
    return this.insertBefore(n, null);
  }
  append(...kids) {
    for (const k of kids) this.appendChild(typeof k === "object" ? k : new Text(String(k)));
  }
  remove() {
    this.parentNode?.drop(this);
  }
  addEventListener(type, fn) {
    this.listeners[type] = fn;
  }
  click() {
    this.listeners.click?.({});
  }
  get textContent() {
    return this.childNodes.map((c) => c.textContent).join("");
  }
  /** every element below with a `data-part`, by it (the last of one name) */
  get parts() {
    const out = {};
    const walk = (e) => {
      for (const c of e.childNodes) {
        if (c.nodeType !== 1) continue;
        const p = c.getAttribute("data-part");
        if (p !== null) out[p] = c;
        walk(c);
      }
    };
    walk(this);
    return out;
  }
}

/** `run()` with this DOM as the page's `document`; what it answers, once its promise is done. */
export async function withDom(run) {
  globalThis.document = { createElement: (tag) => new El(tag) };
  try {
    return await run();
  } finally {
    delete globalThis.document;
  }
}

/** The renderer `mount` mounted on `ctx` ({id, agent, page, reflect}): {body, unmount}. Inside `withDom`. */
export function drawn(mount, ctx) {
  const body = new El("div");
  const unmount = mount({ ...ctx, root: new El("div"), body });
  return { body, unmount };
}
