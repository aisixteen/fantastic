# E91 `system_views` — the system agents' cells

#55: power, network, audio, displays, notifications and lock are host agents, each
drawn by its bundle's renderer (`fantastic-system-agents/src/renderers/<id>.js`, an ES
module the canvas page mounts in the frame body's shadow root; canvas spec §1.5). The
test runs on every OS: the agents are made by hand with their real handler modules
(`<id>.tools`), each a child of the canvas (`canvas_root`) created with `meta` (the canvas
places it; it reaches its children by position, no grant fields), module and verbs read
from the agent's Rust source. The OS ports are Linux's, so each cell is fed a fixture
state as the agent's own `state` event (the operator's emit, what the agent does itself
after a change). The real OS is never touched.

1. each cell mounts (its renderer drew in its frame's shadow root);
2. the fixture is drawn: battery 71% and "on battery"; two audio rows at 70% and 25%;
   the SSIDs, the device and the saved connection; two notifications; an output with
   its mode; the lock's auto-lock minutes in the box;
3. `{available: false, why}` shows the why and no enabled control (power's carries
   its `can`, as the agent's own does);
4. each control driven (power suspend, audio range and mute, network deactivate and scan,
   notifications dismiss, displays brightness, lock Lock now and set auto-lock) makes a
   call on THAT agent: the renderer's `web_call`, sent on by the agent to itself as the
   verb (`[n] <id> call <verb>` in the host log), a verb of its `VERBS`; the err line
   shows the refusal; no other system agent gains a call. Only while the real agent does
   not report `available: true`: off Linux the handler is not registered, on Linux
   without the service it says `unavailable`. With a real OS behind it nothing is
   clicked (no run suspends a machine);
5. the renderer's source names no target (it reaches its agent through `ctx.agent`
   alone: no `fantastic.send/watch/emit`), and the controls made no call on `kernel` or
   `exec`;
6. no page error.
