# E91 `system_views` — the system agents' views and the lock screen

Power, network, audio, displays, notifications and lock (#55) are children of the sidebar, made
by the kiosk's first run. Each is drawn by its bundle's renderer
(`src/fantastic-system-agents/src/renderers/<id>.js`, an ES module mounted in a shadow root). The
page mounts all six in its left column, below what is seen of it; the search box of the agents
list finds an agent's row, and a click on the row opens the view in the main pane. The test reads
and presses it there.

The OS ports are Linux's, so a view is fed a fixture state as the agent's own `state` event. The
real OS is never touched: a control is pressed only while the real agent does not say
`available: true`, so no run suspends or locks a machine.

## The views

0. the first run made each agent under the sidebar, with the module its source names, and the page
   mounts its view in the left column;
1. the search box finds its row, and a click on it opens the view in the main pane;
2. the fixture is drawn: battery 71% and "on battery"; two audio rows at 70% and 25%; the SSIDs,
   the device and the saved connection; two notifications; an output with its mode; the lock's
   auto-lock minutes in the box;
3. `{available: false, why}` shows the why and no enabled control (power's carries its `can`, as
   the agent's own does);
4. each control pressed (power suspend, audio range and mute, network deactivate and scan,
   notifications dismiss, displays brightness, lock Lock now and set auto-lock) calls that agent
   (`[n] <id> call <verb>` in the host log) with a verb of its `VERBS`; the err line shows the
   refusal; no other of the six is called;
5. the renderer's source names no other target, and nothing the views did called `kernel` or `exec`.

## The lock screen

The lock's view draws it (#844) over the whole page, from any place the view is mounted. It is a
lock of the user interface, not a security boundary: a program that runs as the user, or a script
of the page, is not stopped by it. The container has no logind, so what the page reads as it loads
and what `unlock` answers are given to the page in the agent's place (`answers_js` in
`e2e/src/browser/kiosk.rs`).

7. nothing is on the page while unlocked; `locked: true` puts one lock screen over the whole page,
   though the view is mounted twice, with the keyboard in its PIN box; it stays through Esc,
   clicks, the wheel and Ctrl+K; Tab reaches nothing behind it; digits go to the PIN box; the
   page behind hears no input;
8. Enter calls `unlock` and the agent's refusal is shown; a wrong PIN, the wait (`retry_at_ms`, no
   PIN is sent during it) and an agent that is not available are shown; a phone's page is covered;
   it is drawn in the page's skin;
9. only `locked: false` takes it away; the keyboard is back where it was and the page works;
10. it covers with the sidebar hidden, and after the page is loaded again while locked; the answers
    `busy` and `wrong_pin` are shown; the right PIN takes it away; no PIN is in the host's log;
11. a person's input calls `activity` once in 10 s, and not while the idle lock is off;
12. no page error.

## Run it

In the base's container (`e2e/in-container.sh` at the top of the repository), from there, with the
kiosk's binary as the CLI under test. A folder of prebuilt binaries holds it under the CLI's name;
the two others are named there and not used by this test. With the base's program, as in the base's
run of every test, it is skipped and says why.

    (cd kiosk && cargo build --workspace --locked)
    cargo build --manifest-path e2e/Cargo.toml --locked
    mkdir -p kiosk/target/e2e
    cp kiosk/target/debug/fantastic-kiosk kiosk/target/e2e/fantastic
    touch kiosk/target/e2e/screenshot kiosk/target/e2e/embedder
    E2E_ARTIFACTS=$PWD/kiosk/target/e2e e2e/in-container.sh --no-model --id system_views

A debug build: the test switches the skin through the debug page hook. Its pictures (each view and
the lock screen) are in the run's folder, `canvas/<stamp>/system_views_fit/`.
