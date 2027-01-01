# E353 · page_details — small promises of the canvas page that only a real page can break

A group of its own (#925): one launch, one stub model, one page per case. Its checks are named `<case>: <check>`. #351: each of these had units only, and each needs the whole product, because what it reads is what a browser drew after the page was opened, an event came from the kernel, or a file was asked for by a link.

Scripted (a stub vLLM model, no key), with a browser (`costs: free`).

| case | check | what |
|---|---|---|
| `E353_newest` (#217) | 1 | a chat whose rows fill at least three pages of its history opens with its newest message last, the view at its end, with nobody scrolling |
| | 2 | the rows of the older pages are drawn above, out of the view |
| `E353_finished` (#983) | 1 | a chat has an exec agent run a command; the message that says the command ended is one muted row at the left, and the person's own bubble beside it is at the right, on another background |
| | 2 | that row holds its head on a line of its own, then the command's result, one field a line |
| `E353_steady` (#989) | 1 | a chat is held in the middle of its answer and the agent list says its phase once more; after the page received that, the row and the running border of its picture in the agent list are the elements they were |
| | 2 | the phase that comes next is drawn: the row says done, with no sign on its picture (#1523) |
| | 3 | the model stops while a command it ran has not replied: the row and the chat's head say waiting, and the row says done only after the reply |
| (#1522) | 5 | the row of another chat in the agent list is the same element through all of it |
| (#1507) | 4 | as that reply lands a light runs over the call: seen from its start, moving, a second long |
| `E353_goes_on` (#1519) | 1 | a chat makes two calls and goes on from the first reply with a command of a minute; the second reply is read and answered while that command runs, and the chat's head says waiting |
| | 2 | the long command's end is read too: four requests all in all |
| `E353_icon` (#984) | 1 | the page's head links an icon |
| | 2 | the link, asked for by the page, answers 200 with an image type, and the browser decodes a picture from it |
| `E353_hidden` (#1251) | 1 | the person hides the lists of the sidebar; the canvas says its `redraw` of the sidebar, and the page draws the sidebar anew without a reload |
| | 2 | the lists are still hidden |
| `E353_folders` (#222) | 1 | two of three folders are open in a file tree; after a reload the same two are open and the third is closed |
| | 2 | one of the two is deleted while no page is open; the page opened again shows the other one open and no row for the deleted one |
| | 3 | that page logs no error |
| `E353_opens` (#1469) | 3 | every agent of the shipped tree answers the page's `reflect` and gives it its view; no key store gives it a key; a click on each row of the agents list opens that agent, none shows a refusal, in what its view reads and in the views inside it too (#1505, #1508) |
| (#1506) | 4 | the terminal agent's view says `no job running`, `2 jobs running` while two run, and `no job running` again; the terminal starts under their lines each time |
| (#1500) | 5 | a chat shown in One shows its newest message again after Free and One |
| (#1522) | 6 | a terminal is opened from the agents list and left for a chat; its program then prints 400,000 characters and ends, and none of them comes to the page |

The old rows are messages sent to the chat before any page is open, until the history the view reads comes in three pages. What new rows do to a view that is open is E157's (`12c` and the scroll checks after it). The order in which the pages are put together is a JS unit too (`src/tui/web/canvas/tests/`), as is how an end message that holds no JSON is shown. In `E353_steady` the element is marked, not pictured: a row drawn anew is another element, and its animation starts again. That a row redrawn for another reason takes its animation up where it was is a JS unit. What the tree's view-model restores and saves is a JS unit too; `E353_folders` reads whether the page gives it a place to save to.
