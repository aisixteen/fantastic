# `agentic_advanced/` — structures that outlive the conversation

The hard end. Not "can a model call a verb" but "can it leave behind something
that keeps working after the builder walks away".

| test | what it proves |
|---|---|
| `subai` (E30) | a sub-agentic routine — a new AI, a new code agent, the clock at the AI, the multiplier in code — that still works once the conversation ends |
| `subai_graph` (E31) | the same build, scored as a GRAPH — edges, not just nodes |
| `graph_shape` (E32) | A/B: does naming the graph change the shape the model builds? |
| `inquiry` (E33) | it asks the person with its own inquiry, and the answer steers what it does |
| `self_complete` (E34) | it finishes a small task and ends its chain with an answer that holds no call |
| `long_task` (E358) | one task of 21 dependent steps at a simulated workshop, given once and never reminded: every step once and in order, the receipt told, ended by itself inside five minutes; one arm answers at once, one late and out of order |
| `multisubai` (E36) | three solvers, three oracles, one code — the harness builds and kicks off; the swarm solves |
| `multisubai_build` (E37) | the creator builds the three-solver team, sleeps, is woken by its conclusion, validates, deletes the fleet, stops |
| `self_managed_groups` (E124) | a master AI runs up to `MAX_GROUPS` worker groups (worker AI + editor + runner) from its prompt alone — creates, checks and deletes each; the harness builds no group. Scored on the bound, orphans, every suite green and the master's prompt staying bounded; run at 1 and 3 to compare walls |
| `pause_resume` (E126) | FREE (no model, a scripted provider): `pause` holds every message in order in the memory store, a kernel restart keeps the pause and the queue, `resume` releases the held messages in order after one resumed row, none lost or duplicated |
| `new_tool` (E160) | the model writes a Python program into a folder, makes it live with `create_agent` (a `py_agent` agent under itself: no `*`, its own `can` unchanged), calls its verb and answers with its value |
| `new_tool_twin` (E162) | FREE (no model, rust runtime): the same call sequence from a scripted model — write the program, `create_agent` of a `py_agent` under the AI, a self-widening of its `can` refused as the unknown answer, `reflect part=schema`, call, answer |
| `subai_key_twin` (E167) | FREE (no model, rust runtime): the builder hands its new chat the key store line in the create, before the provider exists — the first completion carries the key; a `can` rewrite without the line refuses it; one that keeps it restores it |

**Wiring here includes the lines.** The substrate is deny-all: a new agent holds
no lines and reaches only its own tree, so a builder that only creates agents has
built a pile, not a graph. A line is the CALLER's own (`can`): the builder puts
what it makes under itself (position), and hands a new agent only lines it holds
itself. `subai`'s task says so explicitly — it did not always, and the omission
cost real runs that scored as model failures while the fixture was withholding
lines the task required. The free twin `subai_key_twin` (E167) and the scripted harness test keep that line honest.

These are the most expensive tests in the suite: long idle windows, high pass
caps, and several model-driven agents alive at once.

E124 (self-managed groups) needs a model key and the polyglot clone. Without a
ready backend or without the clone it prints `E2E-SKIP` and the runner reports SKIP.
A real run needs `MAX_GROUPS=1` and then `MAX_GROUPS=3`, and an operator runs it,
not CI.
