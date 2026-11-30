# E88 `terminal_renderer` — the terminals' renderer per webview

Phase 7 (#52): a view's terminals draw with the shared WebGL renderer, except
in WebKitGTK (the app on Linux, GNOME Web), where `auto` uses xterm's DOM
renderer. WebKitGTK can back WebGL with a slow path that reports no error, so
it is known by the webview: by the shell's flag
(`__FANTASTIC_SHELL__.webview`), or else by the user agent. The view's
`terminal_renderer {name?: auto | webgl | dom}` switches them live.

Seeded: 4 terminal cells with their exec agents (E65's `seeds(4)`), each
running E65's `ticker.py` through its backend's `write`, so 4 terminals stream
5 lines/s. The host-side jobs are shared by every lane.

THE MEASUREMENT, the same in every lane: `window.__measure(cid, mk)` types
`: <mk>\r` through xterm's `input` (its `onData`, as typed). Each sample has
two marks from that keystroke: RENDER, the first render that shows the echo,
and PRESENTED, two animation frames after it, so a slow presentation path
counts. In between come the page, the
WebSocket, the host, the PTY echo, the output, xterm's parse and the render.
There are 8 rounds × 4 terminals = 32 samples per renderer, 150 ms apart; one
still unanswered after 5 s counts as 5000 ms. Each renderer also gets one 1 s
rAF frame-rate sample, for information.

CHROME LANE (every OS, `rig.page(1400, 900)`):

1. `terminal_renderer` with no name answers `in_use: webgl` and a `why`
   starting `auto: not WebKitGTK`; every terminal frame body has
   `dataset.renderer === "webgl"`;
2. measure → `chrome/webgl`;
3. `window.__rProbe = 1`; `terminal_renderer {name: dom}` → within 5 s every
   terminal is `dom`, `.frame-body.webgl` is undefined and `.xterm-rows` holds
   text; `__fantasticWebgl.renders` does not move over 1 s; `__rProbe` is still
   1 (no reload); the view's `agent.yaml` holds `terminal_renderer: dom`;
4. measure → `chrome/dom`;
5. `terminal_renderer {name: auto}` → every terminal is back on `webgl`; the
   view's `agent.yaml` holds `terminal_renderer: auto`;
6. THE FLAG PATH: `Page.addScriptToEvaluateOnNewDocument` sets
   `__FANTASTIC_SHELL__ = {name: probe, os: linux, webview: webkitgtk,
   backdrop: web}`, the page opens again → `auto` answers `in_use: dom`,
   `why: auto: the shell's webview is webkitgtk`, and the terminals draw with
   DOM.

WEBKITGTK LANE (Linux only, and required there; run after the Chrome page is
closed): a real WebKitGTK webview (`_lib/webkitgtk_host.py`, gi `WebKit2` 4.1
on GTK 3, as Tauri 2 uses it, under the system `/usr/bin/python3`, in
`xvfb-run -a` with no display). With no WebKit2 4.1 the probe FAILS:
"install python3-gi gir1.2-webkit2-4.1 xvfb". On macOS and Windows the lane is
not run, and `info` says so.

7. the page with no flag → `auto` answers `in_use: dom`, `why: auto: the user
   agent is WebKitGTK's`; the terminals are `dom` (`info.webkitgtk_ua` is the
   user agent);
8. measure → `webkitgtk/dom` (= auto);
9. `terminal_renderer {name: webgl}` → measure → `webkitgtk/webgl` (information
   only); then `auto` again.

CHECKS: auto is webgl in Chrome · the switch to dom is live and complete · auto
comes back · the setting persists on the view · the shell's flag picks dom ·
every Chrome-lane sample answered · Chrome auto keystroke → render p95 ≤
`LATENCY_P95_MS` (250). On Linux also: auto is dom in WebKitGTK by its user
agent · WebKitGTK auto keystroke → render p95 ≤ `LATENCY_P95_MS` · WebKitGTK
auto PRESENTED p95 ≤ 1.5 × Chrome auto presented p95 + 20 ms on the same runner.

WHICH MARK EACH BOUND TAKES (#84, from the first full run). The absolute bound
is on RENDER: the two frames the presented mark adds are the runner's frame
rate, not the input path. Windows CI's headless Chrome draws at 10 fps, so
those two frames cost 100–200 ms on their own; its presented p50 and p95 were
260/284 ms, while a 19 fps container measured render 83–91 ms against presented
249–254 ms. The relative bound keeps PRESENTED: a slow presentation path is
WebKitGTK's risk, and Chrome on the same runner is its measure.

`info.table` is `{lane: {renderer: {p50, p95, max (presented), render: {p50,
p95, max}, n, unanswered, fps}}}`, and the verdict line carries each lane's
render and presented p50/p95, so a CI log keeps them on a pass too. When a
latency bound fails, the numbers go on #52 and the bound stays: changing it is
the maintainer's call.

`E2E_SYSTEM_PYTHON` names the WebKitGTK host's python, for a machine whose
`/usr/bin/python3` is not the distro's (its python3-gi would not load).

## The Rust twin (`probe.rs`, #779 wave 6)

`probe.rs` plays the same checks as `probe.py` (`test.yaml` still runs the Python probe until the
canvas phase validates it; run the twin by hand with
`fantastic-e2e probe src/tui/e2e/tests/canvas/E88_terminal_renderer`). The Chrome lane is the
shared CDP client. THE WEBKITGTK LANE NOW RUNS UNDER WEBKITWEBDRIVER (`fantastic_e2e::webdriver`, one
W3C client over `http.rs`, shared with the Linux app e2e): `WebKitWebDriver` (under `xvfb-run -a -s
"-screen 0 1600x1200x24"` when there is no display) opens WebKitGTK's `MiniBrowser` in automation
mode, the window is set to 1400 x 900, and a script is `execute/async` of `return await (expr)`. No
python3-gi: install `webkit2gtk-driver xvfb` (the lane FAILS naming that when they are missing).

What differs from the `gi` window the Python twin opens (`_lib/webkitgtk_host.py`, a bare `Gtk.Window`
with `enable-webgl` on and no `WEBKIT_*` variables):

* the window is MiniBrowser's, in automation mode, not a bare `WebKitWebView` (not measured: any difference in its settings beyond the two below);
* the viewport is smaller than the window: a 1000 x 700 window measured `innerWidth` x `innerHeight` =
  1000 x 662 (38 px of the window is MiniBrowser's own chrome), so a 1400 x 900 window gives about
  1400 x 862 where the bare `gi` window's page filled it. The probe records the page's real
  `[innerWidth, innerHeight]` as `info.webkitgtk_viewport`;
* the user agent seen on the rig (WebKitGTK 2.52.6) is `Mozilla/5.0 (X11; Ubuntu; Linux x86_64)
  AppleWebKit/605.1.15 (KHTML, like Gecko) Version/60.5 Safari/605.1.15`; the `gi` window's was not
  measured; the probe reports the one it sees as `info.webkitgtk_ua`, and step 7 checks `auto` takes it for WebKitGTK's;
* WebGL is on by default in MiniBrowser (measured: the renderer string is `WebKit WebGL`), as the
  `enable-webgl` of the Python host made it; step 9's information-only WebGL measurement is
  unchanged in meaning;
* the X screen is 1600 x 1200 where `xvfb-run -a` gave 1280 x 1024, so the 1400 x 900 window fits it;
* the `WEBKIT_*` variables are still dropped from the driver's environment, and `NO_AT_BRIDGE=1` set.

The README's list of latency bounds above is what the checks were meant to be; neither probe computes
them (both only report the numbers in the verdict line), and the Rust twin does the same.

The Python host and client (`_lib/webkitgtk.py`, `_lib/webkitgtk_host.py`) stay with `probe.py` and
go with it when the Python twin is deleted.
