# E52 `hydrate_scale` (scripted)

The dara regression (55 s to render, fixed to ~5 s by incremental row reads). 300 children of `canvas_root` (file views) written on disk in one batch before the boot; the canvas places them at boot.

**PASS**: all 300 frames render within `render_seconds` of the page opening.
