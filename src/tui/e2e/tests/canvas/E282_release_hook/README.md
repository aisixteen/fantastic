# E282 · release_hook — the release page guard of the debug page hook (#922)

Free (`costs: free`, no model). The probe takes `fantastic-tui` twice, in release and in debug: the
run's prebuilt `fantastic-release` and `fantastic-debug`, or each built into the e2e target. It never
takes `FANTASTIC_BIN` (its profile is unknown). It opens the canvas page of each over one project.

**PASS** when every check holds:

| check | what |
|---|---|
| 1 | the release build's page draws the canvas |
| 2 | THE RELEASE PAGE GUARD: the release page has no `window.__fantastic` |
| 3 | THE NEGATIVE CONTROL: on the debug build's page the same guard, after the same wait, fails and names `window.__fantastic` |
| 4 | debug: `state()` answers the canvas (`canvas_root`) with every key of its shape |
| 5 | debug: `set({view_mode: "spatial"})` switches in place: the state and the canvas's `data-view` say `spatial` |
| 6 | debug: `set({viewport: "column"})` forces the column class (the view drawn is `col`); `set({viewport: null})` gives the window's own width back |
| 7 | debug: `set({skin: "day"})` installs the skin: the state and `<html data-skin>` say `day` |
| 8 | debug: `set` refuses an unknown key, naming it |
| 9 | no page error on either page |

Every wait is an event of the page, never a beat.
