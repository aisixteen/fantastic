# E158 `sidebar_render` — the sidebar view as drawn in the canvas's tree cell (#608, #698, #714)

**The Tree group (#925).** This folder hosts the group: `probe.rs` runs the cases its `test.yaml`
lists under `cases:`, in order, on ONE host, each its own pass or fail under its own budget, each
check named for its case (`E89: 1 …`); `--id E89` runs the whole group. Each case's body is its
folder's `case.rs`:

| case | folder | budget s |
|---|---|---|
| E158 | `E158_sidebar_render` (this one, below) | 300 |
| E89 | `E89_file_tree` | 600 |
| E90 | `E90_tree_drag` | 300 |

- The launch: a debug CLI with the vLLM feature (the page hook), the parity OpenAI chat stub, and
  what E158 needs at boot that no page call makes: its tree cell with its lines, `files` placed in
  the canvas, the chats `c714a`, `c714b` with their lines on the stub, the exec agent `c1002_exec`.
- Each case writes its own project files at its start (`docs/a.md` is `# a` for E158, the
  Markdown for E89, `# Title` for E90) and makes its cells by the page's `create`.
- The reset before E89 and E90: what the last case made by `create` and every other new child of
  the canvas (a drop, a row's open button) deleted; the lists' watches let go (the agents column's
  list and the tree cell, as their Files switch does: E89 reads every path the bridge holds);
  E158's four seeds hidden. Each case's last page clears the page's storage as it closes.

As the group's first case it runs on the launch as it is. A fresh canvas places the agent list (`agents.tools`, a child of the canvas) at its left, a cell like
any other: its renderer draws in the frame body's shadow root, and the probe runs the view's
own expressions there with `document` bound to that root. Seeded: the project's
`notes.txt` and `docs/a.md`. No other cell; part 8 adds two chats on a scripted model.
The tree cell is seeded as the blueprint grants the sidebar's agent list (`agents`): `files_id:
files` and its own lines, `reflect` on the kernel root (its `tree` and `chats` reads) and `list`,
`watch_path`, `unwatch_path` on `files`; the canvas holds both, the cap. Without the root line its
reads are refused as `no agent 'kernel_state'` (an agent with no line on a target is told it does
not exist). The tree cell is hidden in the wide run (its list, drawn before the column's, has the
same rows; the wide run reads the column's) and shown in the narrow run, where it is the only list.

It runs once in each Chrome run its registry tag (`layout`) lists (#926); each check name starts
with its run (`wide: 4b …`). There is no `webkit` run: WebKitGTK's driver has no wheel, drag or
keys (`chrome_only` in the registry; an info note says so). The wide run drives the list in the
agents column (all the checks below); the narrow run (under the 768px breakpoint) draws no sidebar,
and the list there is the canvas's tree cell, a column of the column view:

- narrow 1a: the page draws col, and no agents column (no list in its slot, no show/hide control);
- narrow 1b: the column view draws the tree cell's agents list, the two chats rows of it;
- narrow 4b: a click on a chat row of that list selects the chat on the page;
- narrow 7: no page error.

The rest (the column's switches, filter and file rows, 8 and 9) is the wide run's: an info note
says so; the list the column view draws is the same renderer, and the chats' states and the job row
do not depend on the page's width.

0. the start (#1327), on a page of its own before the wide and the narrow run: the files and the two chats are hidden as cells, so the page would open on the exec agent, a tool the compact list has no row for; the list picks its first chat, as a click would: the page selects it, its row is marked and wide fit draws it with its text box (0a); a reload starts the same way, and a row the person clicks then stays the one selected (0b); under 768px the page selects the first chat too (0a);
1. the tree cell is drawn at the canvas's left (not full screen) and the view's parts are drawn, in the mock's layout: the header, the Agents nav with the tree, the
   filter field and the Files switch (off); the "Waiting for you" box is hidden (nothing asks);
2. agent rows are drawn: the root (depth 0), `canvas_root` and `files`; no file row yet;
3. the Files switch on: the project's `docs`, `notes.txt` (and the other root entries) are rows
   INSIDE the tree, one level below the `files` agent; opening `docs` shows `docs/a.md`;
4. a click on a chat's row opens its view on the canvas (a cell is drawn for it, not full screen);
   4d a click on a file's name opens it: in fit a previewer of it fills the pane and its row is the
   one selected; 4e after a chat was picked, its open button shows that same view (one view of it);
   5e a file's open button opens it on the canvas (a previewer of it is a cell, drawn); 5f (#923)
   a folder's open button (`docs`) does the same with a folder view of it, a new cell;
5. a reload: the switch is still on and `docs/a.md` is drawn again without a click (the open
   state is kept by the page and given back to the view);
6. the filter narrows the tree to the match and the rows above it, and the ring around the search box is seen whole (#1513);
7. no page error is logged;
8. agent states (#714): two `vllm_backend` chats `c714a`, `c714b` on the parity OpenAI chat stub
   (a scripted model, no GPU; the newest message's marker picks the answer), made as the canvas
   makes every AI (`canvas_root create`). A has `transport_retries: 1`, so a stream that dies
   twice fails the call. Each state comes
   from the chat's real path and is checked on A's row (badge class, glyph, colours against the
   skin tokens, the word under the name, the face's filter):
   - at rest: no badge, no word;
   - the group's fold twisty (8a2, #923): the canvas heads the two chats' group in the compact
     list; a press folds it (the chats' rows leave), a second press unfolds it (they come back);
   - Working: a line around the whole picture with a light that runs in it, no circle beside it (#1523): `thinking` (the stub holds its answer; a second message meanwhile keeps it
     Working and is read by the next pass), `writing` (the answer's first line, then a hold), `retrying` (a stream that dies);
   - Done: a call that completed: no sign on the picture (#1523), its word kept after the call;
   - Failed: the retried stream dies again: × on error, kept (#795: nothing re-runs it);
   - an empty answer (no text, no call) fails its pass at once, nothing asked again (#1359):
     Working, then Failed, read from the row's drawn states (a MutationObserver);
   - a hand-off: A sends B a slow message and ends its answer there (#795): B thinking,
     A's own call done; B's answer wakes A: Working, then Done, read from the drawn states;
   - Asks you: A asks the person with its own inquiry: `?` on warn; a click on the Waiting for you
     row of A's question selects A, on the page and in the list (8j5, #923); answered in the chat (a message with its `re`), the badge goes;
   - a press keeps its row: with the focus in A's input the button goes down on B's row, A runs a whole call, the button comes up: B is selected (8k);
   - a job (#1002): A (its record holds a `start` line on the seeded exec agent `c1002_exec`, which allows `sleep 15`) starts it; the exec agent's row in the list shows `1 job` while it runs and no job once it ended (9a-9c);
     A's head shows `1 job` too (#1290: from the reply to A's own `start`), and a press on it lists the job (`on c1002_exec · sleep 15`, its own row read on `c1002_exec`); once its end message is in A's rows, the head shows none (9d, 9e);
   - a sender's picture (#1312): every sender line of A's chat has a picture before the name: B's line (its message of 8i) the one B's row has in the list; the page's link agent's lines (what the person sent) the placeholder, as it has no row in the short list, the same while the whole tree is on (where it has a tool's row) and off (9f);

10. a chat that holds `update` of the files agent's `root` and `allow` changes what it serves
   (`update_agent`), as a lead does, with the page open: the list shows the folder it serves now
   (10a) and follows it, a file made there and one removed (10b); a folder outside the work folder
   is refused, the chat told and the list as it was (10c); one folder of the project served, that
   folder alone is shown, open as it was (10d); `allow` widened again, the rest comes (10e); the open
   folder moved away and back with one file more shows what it holds now (10f); no reload.
   10b fails now and then (#1424): the info's `served: late.md` holds each of its two waits, the rows
   shown and the files agent's own listing as it ended, and the agent's `changed` events for the file.
11. a cut name (#1364): the pointer on a file whose name the list cuts shows it whole, inside the
   page (11a); on a name that fits it shows nothing (11b); resting on a
   file in a folder shows its path (11c). The box covers what is under it
    (#1510).
12. the width (#1364): the sidebar's edge dragged right makes the list wider by as much and the
   canvas takes the rest (12a); a reload keeps it, from the browser's `localStorage` (12b); dragged
   left it is narrower (12c).
13. the keyboard (#1366): Enter on the lists' show/hide control hides them; the canvas is wider, and the
   control keeps the focus in the strip it then stands in (13a), so Enter again shows them as they
   were (13b).

   With `E158_SHOTS=<dir>` the probe saves the tree cell (`tree-<state>.png`) and A's and B's rows
   at 3x (`rows-<state>.png`; some also in the light view skin, `-light`) per state, and the
   mock's "Agent state" section light and dark (`mock-agent-state-<theme>.png`; the mock path is
   `TEAM_MOCK`, default the team checkout's `design/mock/states.html`).
