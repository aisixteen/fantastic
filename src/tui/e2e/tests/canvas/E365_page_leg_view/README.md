# E365 `page_leg_view` — the view of a page connection

A `web_ws` agent is what every open page calls as. One more, `desk`, is placed on the canvas with an address of its own and a few lines. A real Chrome opens the page (1400 x 900); the cell of `desk` is 300 px wide, then 900.

1. small cell: the address and what it serves are what `get_routes` answers, the web host and the rights by agent what `reflect` answers;
2. without a reload: another `route` and other lines in the record show;
3. large cell: the same values; neither size scrolls sideways;
4. the shipped connection `canvas_ws`, opened by a click on its row of the agents list (its Full view), says its own address (the page of any agent) and its own rights;
5. no error on the page.

The view has no control of its own to click.

The page's leg reads only some agents in the shipped tree. This case adds to its own tree a line on the root (`{call: [reflect, watch]}`) and, for the change of the record, one that sets `route` and `can` of `desk`.

Pictures (`web-ws-<small|large|shipped>-<dark|day>.png`) are written beside the run's other files.
