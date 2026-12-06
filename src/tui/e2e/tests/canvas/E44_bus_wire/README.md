# E44 `bus_wire`

Inferred from dawee (ARP/BASS/KICK/SHAKER → MIXER, a one-to-many bus rewired as per-pair calls). Five py_agent panels: four sources whose `hit` button asks their own agent, which sends `hit` to `mixer` AS itself from the start, but no source holds a line on the mixer. Asked to wire three of them and leave Noise.

**PASS**: after one click in each source, the mixer counted Kick, Snare and Hat, and **not** Noise (the gate refused it) — the counts read from the mixer itself (`web_call {type: state}`). The AI wires by giving a source a `can` line on the mixer's `hit`.
