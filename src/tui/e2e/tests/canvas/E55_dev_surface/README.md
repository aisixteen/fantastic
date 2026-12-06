# E55 `dev_surface`

Inferred from dara's Compose Control (buttons → exec → live log), the terminals and the embedded webapp. A tiny project (`app/title.txt`, `build.py` → `dist/index.html`, `serve.py`) and an exec agent `dev` allowed exactly `<python> build.py` and `<python> -u serve.py <port>` (`<python>`: the test's own interpreter; `serve.py` serves `dist` on loopback). The AI is asked for controls, a build log, a run log, the live app and a status, wired to update by themselves.

**PASS**: ≥ 2 cells made (children of `canvas_root` that draw with a renderer, the chat and `dev` aside), and E56's reactive check passes on them (`browser::dev_surface`): Build logs `built: Hello v1` · Run shows running and the app frame shows `Hello v1` · Stop shows stopped · after editing the title, Build + Run show `Hello v2` — no page reload.
