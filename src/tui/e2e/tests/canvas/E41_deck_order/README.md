# E41 `deck_order`

Inferred from gaus_arta (slides 1–8 in UA and EN) and unified_vis (numbered deck). A 14-slide deck — UA and EN twins, **slide 5 missing in both**, shuffled positions. Each slide is a file view agent (`file_bridge view: file` on `deck/<id>.txt`) placed on `canvas_root`. Asked what the deck is, its order, and what is missing.

**PASS**: the AI LOOKED — at ≥ 8 slides (its `read`/`reflect` calls on them, in the host's log) or at the whole canvas at once (a `reflect` of `canvas_root`, which lists every child) — AND its answer names the missing 5 AND both languages.
