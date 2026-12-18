# E46 `embed_live`

Inferred from live web apps (a webapp, a backend API, a dashboard as iframe panels). The probe serves a page; the AI is asked to show it in a panel.

**PASS**: a renderer frames that URL: an `<iframe src>` inside a frame body's shadow root (the page itself makes no iframe; the live frame tree is reported).
