# E278 · canvas_fit_start — fit on a canvas with no cell (#905)

Free (`costs: free`, no model). A chat (`a`, on a provider that is never asked, seeded as records) is a cell of `canvas_root`;
the page opened is a second, empty canvas, so fit has no cell to show and nothing is picked. The agents
list is the kernel's, so it holds the chat.

**PASS** when every check holds:

| check | what |
|---|---|
| 1 | the page starts in `fit`, and its canvas has no cell |
| 2 | the agents list selects its first agent row, never the kernel's root: that agent alone fills the pane |
| 3 | the list highlights that agent, and it is the list's first agent row |
| 4 | a click on another agent in the list shows that one |
| 5 | no page error |

Every wait is an event of the page (a DOM state), never a beat.
