# E362 `skin_view` — the view of the skin agent

The shipped tree, a real Chrome (1400 x 900). The case is `pick_case.rs`, which E363 plays on the background agent.

The seeded agent's record is moved under the main canvas, so it is a cell: 300 px wide, then 900. The page's connection reads it, follows it and sets its pick by the lines the blueprint gives it.

Small cell:

1. the skins, the one in use, its note and "Default" (the record picks none) are what the agent's `reflect` answers;
   1b. each skin's sample is painted with that skin's own page colour;
2. a click on each skin in turn: the agent's record holds it, the view marks it alone, the page's `data-skin` is it;
3. Enter on a skin's button does the same, and the keyboard stays on the button;
4. a pick another caller writes shows without a reload, and so does a record that picks none.

Large cell: 5. the same values, a click picks, and neither size scrolls sideways.

6. No error on the page.

7. The page's own day and night switch: each press turns the page, the record and what the button says, at 1400 px and at 390 px; a reload keeps the pick.

Pictures (`skin-<small|large>-<dark|day|night>.png`) are written beside the run's other files.
