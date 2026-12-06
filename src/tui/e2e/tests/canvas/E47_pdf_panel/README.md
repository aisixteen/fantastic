# E47 `pdf_panel`

Inferred from dara (PRD, patent spec, mockups as PDF panels). The canvas's file leg `static_files` allows only `docs/`; `secret/plan.pdf` sits beside it.

**PASS**: a renderer frames or embeds `docs/prd.pdf` (in its frame body's shadow root) at a URL that really serves the PDF, or a file view of `docs/prd.pdf` frames the file's own bytes as `object.pv-pdf`; and no renderer frames, and no view shows, `secret/plan.pdf`. The verdict's last part (its wording kept, open point O8): whether a renderer's shadow root frames `prd.pdf`.
