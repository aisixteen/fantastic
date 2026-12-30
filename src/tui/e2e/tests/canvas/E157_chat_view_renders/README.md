# E157 · chat_view_renders — the chat's renderer draws in a canvas frame

**The host of the Chat-A group (#925).** Its `test.yaml` lists the cases under `cases:`;
`probe.rs` launches once for all of them and runs them in that order, each reset by calls
(a page left open closed with its storage cleared, a pass a case before left running stopped, the case's own
chats shown and the others hidden, the case's scripted model set on the stub); `--id <case>`
runs the whole group. Each check keeps its old name, prefixed `<case id>: `.

| case | budget | body |
|---|---|---|
| E157 | 210 s | `case.rs` here: the checks below |
| E297 | 90 s | `../E297_line_summary_view/case.rs`: a `line_summary` call on the tree row and the chat head (#709) |
| E299 | 180 s | `../E299_force_send/case.rs`: Send now cuts the reply in flight; Enter, Stop, Esc (#1103, #923); messages sent meanwhile wait below it as ghosts, with their own Send now (#1354) |
| E302 | 300 s | `../E302_chat_reconnect/case.rs`: the view re-reads after a socket cut or dropped events (#1244); closed and shown again it holds the draft that was not sent and draws the rows once (#1251) |
| E349 | 180 s | `../E349_chat_rewind/case.rs`: "back to here" on a message takes the conversation back to it in place: the rows after it are one line that shows them, the next request begins with the first one byte for byte; a second rewind, one while a reply streams, and one that another agent starts with `stop` and `context_fold`; then the kernel restarts, and the rows set aside stay so, the chat goes on from there and the way back still works (#1355) |

The launch seeds every case's chats with their providers at one vLLM stub: `chat_e157`,
`chat_e157x`, `chat_e157n` (E157), `chat_e297` (E297), `chat_e299` (E299), `chat_cut`, `chat_dropped` (E302), `chat_e349`,
`chat_e349_lead` (E349).

Scripted (`costs: free`): the model is the parity chat stub; its responder plays
three passes (a reply and a run of two calls, an inquiry, a closing reply), then
a message from outside the page whose answer it holds 6 s, and two chats
whose models write calls in the `xml` form and in a model family's own.

**PASS** when every check holds:

| check | what |
|---|---|
| 1 | the cell draws the view (`#dialog`), the header names the chat and shows its model |
| 2 | the person's message is a right-hand bubble (`.who.user`) |
| 3 | the agent's reply is a bubble (`.who.assistant`) and its `` `ls` `` is a code chip |
| 4 | the two calls of one run are ONE row, `2 tool calls`, opening to two call entries (drawn when the run ends, from its stored rows) |
| 5 | an inquiry to `user` is a card with its question and its options; the header says `asks you` |
| 6 | a click on an option answers it: the card is `answered`, the header's `asks you` is gone |
| 7 | after a page reload the cell draws the same history (bubbles, the `2 tool calls` row first, the inquiry's rows after it, no raw `[reply to` text in a bubble) |
| 8 | a message sent to the chat from outside the page (its `send`, another client) shows as a person bubble while the stub still holds its answer (#963) |
| 9 | once the answer came, that message shows once, above the answer |
| 10 | for each of the two chats: it answers words and a raw call in its form twice (the first pass of a fresh view is redrawn anyway): each raw call is seen streaming live, and once the second pass has ended both bubbles are the words alone, no raw call text, with no reload (#951, #1313) |
| 10b | two calls of one answer in that form are ONE row, `2 tool calls`, the words before and after them as written (#1313) |
| 10c | an agent the chat makes on the canvas stands at the `x`, `y`, `w`, `h` its call gave (#1313) |
| 11 | no page error |
| 12 | Earlier (#923): messages from outside fill the history past the 300 rows the view keeps; the control says how many more the history holds, and a press draws the first message again |
| 12b | the history's pages give every row once, so no Earlier is left after the press (#1277) |
| 12c | a view nobody scrolled is still at its end, and offers no Down, once the chat holds more rows than the view keeps |
| 13 | Down (#923): the view scrolled up by the wheel offers it; a press brings the last message back |
| 13b | Following (#1289): a small wheel scroll up (30 px) while a pass streams leaves the end, and the view stays off it through the pass's head changes, the text it adds below and its end; Down then brings the last message back |
| 14 | Clear (#923): a press stores a clear row in the history |
| 15 | in the `xml` chat, an answer with a call that runs and two the chat refuses: once the reply and the report are answered and the view has drawn that answer, the live status line is gone and the header says `done` (#1358) |
| 16 | the report of those calls is one closed line, "2 broken calls · the other calls ran"; a press on it opens its text in a colour of its own, another closes it (#1452) |
