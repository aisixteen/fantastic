# E277 · canvas_view — the view switch `fit | col | spatial` (#905)

Free (`costs: free`, no model). Two chat agents (`a`, `b`, on a provider that is never asked, seeded as records) are cells of the canvas; the
page starts with no remembered choice (the page's own default).

**PASS** when every check holds:

| check | what |
|---|---|
| 1 | the page starts in `fit`; the switch's buttons move it to `col`, `spatial`, `fit` (the pressed button and the canvas's `data-view` follow) |
| 2 | a reload keeps the choice (`spatial`, then `col`) |
| 3 | fit: the first agent (`a`) alone fills the pane (less the switch's strip), with no head, no resize handle and no hint |
| 4 | fit: a click on `b` in the agents list shows `b` alone |
| 5 | fit: hiding the kernels column then the agents column refits the agent to the wider pane; showing them again gives it back |
| 6 | spatial: both cells at their own places; col: both at the column's x and width, stacked |
| 7 | a tab narrower than 768px is forced to `col`, with no switch, whatever was chosen |
| 8 | the light and the dark skin: the fit agent draws and the switch's text is readable against the page |
| 9 | no page error |

Every wait is an event of the page (a DOM state), never a beat.
