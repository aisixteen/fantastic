# Canvas phase: the plan (draft, 2026-12-01)

**Status:** design only. Nothing starts until the owner orders it.
**Inputs:** this conversation, and `/Users/oleksandr/.claude/jobs/cf23fdc4/tmp/use-cases.md` (a survey of 18 projects).

## Owner decisions (as said)

- The canvas has its own view. It is opened, and everything else happens inside it. There is no Home page and no canvas switching.
- Drop the TS kernel completely.
- The main idea is a reactive two-way web interface in agents, so they fit in the canvas or another UI.
- The web channel confines: pull, push and stream. It tells web methods apart from verbs, and proxies nothing unless coded.
- **No new methods** (they would confuse an AI). Add an optional `meta` argument to the CRUD calls instead.
- **Without `meta`:** the canvas places the cell in nearby free space at an arbitrary w/h.
- The canvas listens for creates on itself and reads `meta`. This goes in its docs, so an AI knows it.
- The parent gets its children's CRUD as events. `update_agent` notifies the parent, with no other events. On delete, the canvas drops the frame and the record.
- Canvas memory is hydratable, in **`user/memory`**. The canvas also checks for and cleans up records of agents that no longer exist.
- The frame is like now: its design and buttons (delete, lock, …). Min/max/pin/hide are all saved to `user/memory`.
- With no renderable view, the canvas shows the agent's name, and that is all. (There is no generated view in between.)
- **Drop iframes.** Everything is presumed safe.
- **The browser message channel:**
  - it is needed;
  - the AI docs say the channel exists and that the AI edits the web views to use it when needed;
  - it carries binary data, for the music case (dawee).

## Design

### 1. Kernel: CRUD to parent + `meta`

- `create_agent`, `update_agent`, `delete_agent` and the read take an optional `meta` object. The kernel never reads or stores it, only carries it.
- After a successful write, the **parent** gets one event:

  | child CRUD | event to the parent | today |
  |---|---|---|
  | create | `{type:"agent_created", id, agent, meta}` | exists (`lifecycle.rs:693`); `meta` added |
  | update | `{type:"agent_updated", id, changed:[keys], meta}` | new (today only the state stream, `kernel.rs:344`) |
  | delete | `{type:"agent_deleted", id, meta}` | moves from the root (`lifecycle.rs:866`) to the parent |

  A read sends no event.
- The verbs' docs describe `meta` once: "optional; passed to the parent; see the parent's docs".

### 2. Canvas agent (Rust)

- **State:** one key per canvas in `user/memory`, holding per-child placement (x, y, w, h), hide/min/max/pin, order, and the background. The canvas has a `can` line on `user/memory`.
- **On `agent_created`:** with `meta`, it uses x/y/w/h; without, it takes nearby free space at the default size.
- **On `agent_updated`:**
  - with `meta`, it moves or resizes;
  - if `changed` holds `renderer`, it tells the tabs to redraw that frame.
- **On `agent_deleted`:** it drops the entry and tells the tabs to drop the frame.
- **On boot (hydrate):** it drops entries with no child, and auto-places children that have no entry.
- **Its docs** (reflect) state:
  - the `meta` keys it understands, and the no-`meta` rule;
  - the browser bus and what it is for, and that the AI edits renderers to use it.

### 3. Bundles: web side

- A bundle declares a `renderer` (a JS file it ships).
- **ONE fixed entry (owner: "use web_call"):**
  - In the renderer, `agent.call(payload)` is the only way out to its agent, and `agent.on(fn)` receives the agent's emits (stream).
  - In the backend, the verb is always `web_call`; the handler switches on `payload.type`.
  - The ws leg passes only `web_call`, and only to the renderer's own agent.
  - The AI never invents other web methods.
- A bundle with no renderer is shown as its name.

### 4. One base thin client (canvas page and team page)

- **ws client:** one socket to the page's `web_ws` leg; calls (ack, then settle) and events.
- **Page bus:**
  - `bus.post(topic, data, {to?})` and `bus.on(topic, fn)`;
  - in the page, delivery is by reference, including binary data (ArrayBuffer, typed arrays) and live objects (AudioNode, MediaStream);
  - across tabs of the same canvas, `BroadcastChannel("fantastic:canvas:<id>")` carries a copy (no live objects);
  - the kernel never sees the bus; anything that must persist goes through calls;
  - shared live objects (for example the mixer's input node) are handed over through the bus.
- **Renderer mount:** the renderer gets the frame body and its web methods, and has an unmount hook. It is swapped in place on `changed:["renderer"]`; the frame, its placement and the bus objects stay.
- It replaces team's `page_shim.js` and `view_relay.js` (DRY: one base module).

- **Any agent with a renderer is a page (#848 B1).** The page opened at `?canvas=<id>` draws that agent's renderer full page when `<id>` is not a canvas, over the socket `/<id>/ws`. The source comes from the nearest ancestor that answers `renderer {id}` (the canvas, for the agents under it; an embedder's page agent, for its children, through the public `renderer_of`), else from the agent itself.
- **Opening.** `ctx.page.open(id | {path})` goes to the mounter that mounted the frame (`ctx.page.mount(id, el, {open})`); a mount with no `open` passes it to the next mounter up; past the last, to the page host, which opens an agent at its URL.
- **No canvas (#848 B6).** A product that wants no canvas leaves it out of its own blueprint, through the existing `seed_dir_with`; base adds nothing for it.

### 5. Canvas page

- One canvas, one view, opened by URL.
- **Frame controls go through the canvas's own `web_call` (owner: "Very good").**
  - The page's ws leg calls nothing but `web_call`, and holds no CRUD lines.
  - The canvas backend does the `update_agent`/`delete_agent` and `user/memory` writes, under its own `can` lines.
- **The frame stays as it is** (`canvas.ts:774-790`). The canvas backend maps each control to:

  | control | becomes |
  |---|---|
  | move / resize | `update_agent {id, meta:{x,y,w,h}}` |
  | lock | `update_agent {id, delete_lock}` |
  | hide / min / max / pin / order | canvas state in `user/memory` |
  | delete | `delete_agent` |
  | reload | page-only redraw |

- Terminals stay in the page DOM, with the shared WebGL context and atlas (`vendor-src/addon-webgl`).
- The GL host stays.

### 6. Delete

- `src/lib/ts`: the TS kernel and its build.
- `js_kernel.zip`.
- The Home page and `fantastic-home-kernel`.
- The iframes, `view_relay.js`, the `html_agent` srcdoc panels, and `trusted` mode.
- Proof: a grep list that must come back empty.

### 7. E2E

- **Owner: keep e2e as immutable as possible** (the previous architecture only partly worked). Keep each test's user-visible checks and assertions unchanged; change only the wiring under them (the harness, setup, and how the page is reached).
- Every canvas, home and team browser twin gets a per-test plan under the new contract. Each one is either rewritten and green, or dropped by the owner.

### 8. Existing projects

- The html panels need porting to renderers. Which projects get ported is the owner's choice (see the survey).

## Open points (from the survey): all answered

1. **External pages without iframes: ANSWERED (owner: "yes").**
   - The canvas never uses iframes.
   - An agent's renderer (e.g. a `py_agent`'s) may embed an `<iframe src>` in its own frame body: PDFs, dev servers, VS Code.
   - The canvas docs tell the AI so.
   - The browser's own limit stays: sites that forbid framing will not show.
2. **Renderer scoping: ANSWERED.**
   - Each frame body is its own shadow root, and the renderer gets `root` to query in, so ids and CSS never clash.
   - `window` globals stay shared on purpose (AudioContext, mermaid).
3. **Panels calling other agents: ANSWERED.**
   - CRUD and agent calls go from the frontend to the backend: the renderer's `web_call` reaches its agent, and the handler calls as itself, gated by its own `can` lines.
   - Html to html goes through the bus.
   - The page itself never does CRUD, except for the canvas frame controls.
4. **`.cells` projects: ANSWERED.** Owner: "We will port and test them on my testing phase after e2e aligned. On my order."

## Grants for the page (owner decisions)

- **No canvas isolation for pages (owner, 2026-12-02: "What if we dont need canvas isolation" → "Do").**
  - `web` stays where it is (`user/web`), with every canvas page connecting through the one `canvas_ws`.
  - `canvas_ws` is seeded with one line: `web_call` on the `canvas_root` subtree. Any canvas page may `web_call` any agent in any canvas.
  - No `call_as`/`watch_as`, no forwarding through the canvas, no move of `web`. Open point O1 is closed.
- There is no JS isolation either, so any renderer can send any `web_call` the page can.
- Owner: "Let it be on users responsibility." What runs inside one page is trusted. The docs say this, and that a `web_call` handler validates its own payload.
