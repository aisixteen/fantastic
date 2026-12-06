// mail's renderer (`export function mount(ctx)`): the account, its mailboxes with
// their unseen counts, the sends waiting for the person, and the recent sends. It
// reads its plain `reflect` (`ctx.agent.reflect`) and, through its own `web_call`,
// `list` and `inquiries`, and reads again on what the agent publishes.
const CSS = `
.view{padding:20px max(24px, calc((100% - 780px) / 2));color:var(--fc-color-text-primary);font:14px/1.5 var(--fc-font-family-sans);box-sizing:border-box;height:100%;overflow:auto}
.view *{box-sizing:border-box}
h1{font-size:18px;margin:0}
h2{font-size:12px;font-weight:600;letter-spacing:.04em;text-transform:uppercase;color:var(--fc-color-text-subtle);margin:22px 0 8px}
.sub{color:var(--fc-color-text-muted)}
.card{background:var(--fc-color-surface-raised);border:1px solid var(--fc-color-line-faint);border-radius:var(--fc-radius-card);padding:10px 12px;margin:0 0 8px}
.row{display:flex;justify-content:space-between;gap:12px;align-items:baseline}
.badge{font-size:12px;border-radius:var(--fc-radius-pill);padding:1px 9px;background:var(--fc-color-surface-well);color:var(--fc-color-text-muted)}
.badge.new{background:var(--fc-color-accent-base);color:var(--fc-color-accent-on)}
.warn{border-color:var(--fc-color-status-warn-line);background:var(--fc-color-status-warn-surface)}
.err{color:var(--fc-color-status-error)}
.mono{font-family:var(--fc-font-family-mono);font-size:12px;color:var(--fc-color-text-code)}
pre{white-space:pre-wrap;margin:6px 0 0;font:inherit}
`;

export function mount(ctx) {
  const AGENT = ctx.id;
  const el = (tag, cls, txt) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (txt !== undefined) e.textContent = txt;
    return e;
  };
  const style = el("style");
  style.textContent = CSS;
  ctx.root.appendChild(style);
  const nodes = {};
  const part = (tag, id, cls) => {
    const e = el(tag, cls);
    e.id = id;
    nodes[id] = e;
    return e;
  };
  ctx.body.append(
    part("h1", "name"),
    part("div", "login", "sub"),
    el("h2", "", "Mailboxes"),
    part("div", "boxes"),
    el("h2", "", "Waiting for approval"),
    part("div", "pending"),
    el("h2", "", "Recent sends (since start)"),
    part("div", "sends"),
  );
  const $ = (id) => nodes[id];
  const call = (p) => ctx.agent.call(p);
  const when = (ts) => (typeof ts === "number" ? new Date(ts * 1000).toLocaleString() : "");
  const empty = (box, t) => box.appendChild(el("div", "sub", t));
  let badges = {}; // mailbox -> its unseen badge
  function box(parent, name) {
    const card = el("div", "card");
    const row = el("div", "row");
    row.appendChild(el("span", "", name));
    const b = el("span", "badge", "…");
    badges[name] = b;
    row.appendChild(b);
    card.appendChild(row);
    parent.appendChild(card);
    count(name);
  }
  function count(name) {
    const b = badges[name];
    if (!b) return;
    call({ type: "list", mailbox: name, unseen: true, limit: 100 }).then(
      (r) => {
        b.className = "badge";
        const n = r && Array.isArray(r.messages) ? r.messages.length : null;
        if (n === null) {
          b.textContent = "unavailable";
          b.className = "badge err";
          return;
        }
        b.textContent = n === 100 ? "100+ unseen" : n + " unseen";
        if (n > 0) b.className = "badge new";
      },
      () => {
        b.textContent = "unavailable";
      },
    );
  }
  function render(r) {
    $("name").textContent = r.account || r.id || AGENT;
    $("login").textContent = "sign-in: " + (r.login || "none");
    const boxes = $("boxes");
    boxes.textContent = "";
    badges = {};
    const names = Array.isArray(r.mailboxes) ? r.mailboxes : [];
    if (!names.length) empty(boxes, "no mailbox is allowed");
    for (const n of names) box(boxes, n);
    drawSends(r);
  }
  function drawSends(r) {
    const sends = $("sends");
    sends.textContent = "";
    const list = Array.isArray(r.recent_sends) ? r.recent_sends.slice().reverse() : [];
    if (!list.length) empty(sends, "nothing sent since start");
    for (const s of list) {
      const c = el("div", "card");
      const row = el("div", "row");
      row.appendChild(el("span", "", s.subject || "(no subject)"));
      row.appendChild(el("span", "sub", when(s.ts)));
      c.appendChild(row);
      c.appendChild(el("div", "sub", "to " + (s.to || []).join(", ") + " · approved by " + (s.approved_by || "?")));
      sends.appendChild(c);
    }
  }
  function pending() {
    call({ type: "inquiries" }).then(
      (r) => {
        const box = $("pending");
        box.textContent = "";
        const q = r && Array.isArray(r.inquiries) ? r.inquiries : [];
        if (!q.length) empty(box, "nothing waiting");
        for (const i of q) {
          const c = el("div", "card warn");
          c.appendChild(el("div", "mono", "re " + i.re));
          c.appendChild(el("pre", "", i.text || ""));
          box.appendChild(c);
        }
      },
      () => {},
    );
  }
  function load() {
    ctx.agent.reflect().then(
      (r) => {
        render(r || {});
        pending();
      },
      () => {
        $("name").textContent = AGENT;
      },
    );
  }
  // what an event the agent published asks the view to read again — a closed list:
  // "sends" (a mail was sent), "box" (a message was marked: that box's count), "pending"
  // (a send's question to the person opened or closed), or ""
  function rereadOf(ev) {
    if (!ev || typeof ev !== "object" || typeof ev.error === "string") return "";
    if (ev.type === "sent" && typeof ev.message_id === "string") return "sends";
    if (ev.type === "marked" && typeof ev.mailbox === "string") return "box";
    if ((ev.type === "inquiry_opened" || ev.type === "inquiry_closed") && ev.holder === AGENT) return "pending";
    return "";
  }
  load();
  const off = ctx.agent.on((ev) => {
    const what = rereadOf(ev);
    if (what === "sends") ctx.agent.reflect().then((r) => drawSends(r || {}), () => {});
    else if (what === "box") count(ev.mailbox);
    else if (what === "pending") pending();
  });
  return () => {
    off();
    style.remove();
  };
}
