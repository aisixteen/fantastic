# Changelog

All notable changes to `fantastic-canvas`. This project is pre-1.0 (alpha);
the wire protocol and on-disk `.fantastic/` format may change between releases.

## [Unreleased]

- Fixed, files and the agents list (#1424): a file made and removed again in the moment another path is watched or let go is told as removed. Each such change starts a new disk watch beside the old one: the old one told that the file came, the new one had not looked yet and never told that it went, so it stayed in the list.
- Changed, AI chats (#1527): the `done` call is back. The instructions say to call it only when the task is completed and checked. An answer with text and neither a call nor `done` is asked about once, in the same pass: a model that only announced its next step, or wrote its call in its thinking or inside a code block, stood still without a word. When nothing is added, the answer stands as before and no trace of the question is kept; when a call is added, both are stored as one answer and the call runs. Nobody is asked while a reply is still out or when something came meanwhile (the next request reads it at once), nor in a chat with `empty_retries: 0`.
- New, canvas page (#1526): a night theme beside the day theme, and a button that turns the page from one to the other, at the top right beside the view switch, on a phone too. Night is near black with high contrast, code colours as in a code editor and one blue accent; the background light draws fine lit lines there instead of the day's soft cloth, and stands still with reduced motion. The button writes the `skin` of the page's skin agent: every open page of the kernel turns, and a reload keeps it.
- Canvas page (#1521): a picture, a PDF or a long text that loads leaves room for everything else on the page's connection. All file reads share one queue of small pieces, and how many are on their way follows the line: over 2 MB/s another answer waited up to 2 s behind a large PDF (6 s with a card of eight pictures beside it), now a quarter of a second, and the file takes as long as before. A file that changes while its preview reads it is read once more after that, not once for every change; a read no longer wanted stops. A short file written all the time is shown as it grows; it was shown only when the writing paused.
- Fixed, terminals and the agents list (#1522): a program in a terminal goes on when its view is closed. It stopped after 100,000 characters that nobody read, because the agents list watched every exec agent for its count of jobs, and that counted as a viewer. The list is told when a job starts or ends (`status_changed` names the exec agent, `running` or `done`), so the output of terminals that are not open no longer comes to the page. A change in the list draws the rows it changed and no other: with many files shown, each status of a chat drew all of them again.
- Chat (#1501): an answer with no text and no call is asked again, the same request with nothing added to the conversation. The record says how often: `empty_retries`, default 3, 0 = never. The chat shows the attempt; when every one is empty the pass fails, as it did at once before.
- Canvas page (#1505): the person opens every agent of the tree, one made after the start too. The page's connection holds the reads the views ask (`list`, `status`, `history` and the like) on the root, where it held them agent by agent, for the shipped ones only; an agent made later said `holds no call 'list'`. No key's value comes to the page.
- Fixed, the view of one file (#1508): `prompt.md`, or a file opened as an agent, is shown. The view said that it holds no `list`, because the page waited for another reason before it read the file itself.
- Faster over a slow line (#1509): a chat opens with its newest messages, whole, after two rounds of reads where it took eight one after another; the older ones follow. A view opened again is drawn at once from what it had, and swaps when the kernel has another renderer for it. The whole texts of a chat are read once. An answer over the page's socket no longer waits for the receipt of the frame before it, 40 ms a call. The chunks of a picture or a PDF are read four at a time.
- Changed, web host (#1514): a served file (at most 8 MB) and the page's icon go out with a tag of their bytes. The browser keeps them and asks each time whether they changed: the same bytes are answered `304` with no body, and a changed file is always sent. The canvas page keeps the small pictures of a chat's cards while their files are unchanged.
- Fixed, canvas page (#1515): a file opened in One is no longer left on the free canvas and in the columns when it is closed, or when another agent or view is picked. One that another page shows meanwhile stays on the canvas, and its ✕ hides it with one press.
- Fixed, canvas page (#1516): a press on the head of a cell that lies over another no longer docks the two into a group; it takes a drag. A file opened where a cell lies already is put beside it. A file view that is still loading says so.
- Canvas page (#1523): a chat that is done has no sign on its picture, and the small circle that turned while it worked is gone. At work the border around the picture runs: a thin line with a light in it, the same in the agents list, in a cell's head, on the card of a far cell and in the chat's own head. A question, a failure and a pause keep their signs.
- Fixed, AI chats (#1519): a chat no longer stands still with replies in hand. A reply to an older call waited, unread, until a newer call was answered: with a long `run` up to its deadline, 10 minutes. Every reply is read at once now, whatever else is still out. The chat's instructions say that calls are asynchronous, and that a long command is a job to look at (`status`, `tail`) or to have sent (`monitor`). Five more waits that had no end are gone: the end of a job the store refused for a moment is written when it takes rows again; a message that came during a boot the store refused is read; the asker of an agent that is deleted is told; a question is answered also in a run another message began, when it is the only one open; and a `monitor` whose messages the exec agent may not send is refused at once.
- Fixed, files: a path that is let go is told of no more. A change made right after `unwatch_path` was answered could still be reported once, when the watch was just looking at the disk. And a watched file goes on being reported when its folder is replaced by another one at the moment the folders are looked at.
- Fixed, calls with a name of their own: a named call is not run a second time when it is sent again at the moment the store takes its record. The call left the kernel's memory between the look for it and the answer, so the second send started a new one.
- Fixed, program agents: an agent deleted just as its program starts leaves no program running. A start refused before was tried again during the delete and hid the one on its way, so nobody stopped it.
- Fixed, AI chats: a stop at the moment a finished answer is stored no longer loses that answer. The stop cancelled the request, and the write of its answer with it.
- Fixed, the setup of a chat: an answer given the moment its question is shown, as an AI agent may give it, is taken. The setup called the question over, ended, and the chat went on with its old provider.
- Faster, chat (#1520): a long answer and a long conversation no longer slow the page. An answer being written is drawn once a painted frame, and only what is new of it is read and coloured: a code block was coloured anew, whole, with each piece. When a call or a reply comes, only the new rows are read and shaped, where the newest 300 were, each time. The texts of a closed group of calls are made when it is opened.
- Fixed, AI chats (#1524): a chat paused or resumed in the moment it boots keeps that. The last step of its boot set the pause it had read from its store at the start once more, over a newer one.
- Changed, AI chats (#1333): the chat's instructions say what happens to a call that could not be read: it did not run, it is written again, and after the next accepted answer the broken call and the note about it leave the chat.
- Canvas page (#1517): the page always comes to the newest state. On a slow line the live events that waited more than 3 seconds are skipped and the page reads the state anew; a line gone silent is noticed after 15 seconds and taken anew. The web host no longer cuts a page that is still taking a large frame.
- Chat (#1518): the view glides to what comes at its end, and a row that changes place (a list of calls opened or folded) slides there. Your own scroll is never animated. With "reduce motion" nothing glides.
- Fixed, program agents (#1325): one deleted in the moment its program was about to start leaves no program running.
- Fixed, agents list (#1513): the ring around the search box is seen whole. Its left side was cut off.
- Fixed, a file list that stopped following its folder (#1511): letting go of one folder while the system gives no new watch ended the watch of all the others, with no word. The watch that stands goes on. A watch answered by an agent deleted meanwhile is no error of the page.
- Fixed, a file's path over a white picture (#1510): the box that shows it, and the menu of a view's head, cover what is under them.
- Terminal agents (#1506): the view always says how many jobs run, `no job running` too, and the terminal starts under the whole list. The list lay over the top of the terminal.
- Chat (#1507): when a call's reply lands, a light runs over its row, left to right, green or red. It was a thin edge that was gone in half a second.
- Agents list and chat (#1502): an agent whose model stopped while a reply to one of its calls is still out is shown as `waiting`, and as `done` only when nothing is out. The end of a pass says it too: its `done` status carries `waits: true`; the last reply, when it starts no pass, is told as `idle` with `waits: false`.
- Canvas page (#1500): the Columns view stands its cells one under another on every width, each most of the page high, and scrolls down. A press on an agent in the list scrolls to its cell. An arrangement kept in the browser from before is not taken over.
- Canvas page (#1499): a chat's robot is one and the same in the agents list and in the chat: the same pose at the same moment, and it goes on when you switch between agents. The list says how the chat does; the chat's view only makes that finer.
- Canvas page (#1498): the background light of every look drifts slowly over the page. It is drawn small and seldom, and stands still with "reduce motion" and in a hidden page.
- Chat (#1503): token counts over a billion are shown as `4B`, not `3999M`, over a trillion as `1.2T`, and the titles over the counts write their thousands apart.
- Fixed, chat in Safari (#1497): the view follows what comes after a typed message. It stayed where it was, because Safari moves the scroll position itself and the view took that for the person's hand.
- Fixed, setup (#1495): the first message to a new chat's model after its setup is one request. It was two: the chat asked its model
  first which of the setup's few rows it wants in full.
- Fixed, agents list (#1494): a chat made by a product's own bundle over `ai_chat.tools` is a chat in the list too. Its question to
  the person, its pause after a restart and the colour of its robot are shown; before, its row said `Done` while it waited for an
  answer.
- Fixed, products (#1492): a product whose blueprint brings an agent `lead` starts again. The stock AI chat `lead` is left out then; every other clash of ids stays refused. A chat's setup offers a provider that is there only when its record has what its bundle requires (its address): one shipped empty was offered, and could not work. A chat's `status` says `no_model` while its setup answers.
- A link to another kernel may use TLS: `wss://` in a `relay_connector`'s `relay_url` and in a `ws_bridge`'s address (#1490). It was refused, "TLS support not compiled in", so a relay behind a tunnel or a TLS server could not be reached. The certificate is checked against the public roots and the host's name before anything is sent.
- Fixed, relay links (#1490): a call to a kernel that is not connected to the relay, or leaves it, ends at once and says so. It waited until its deadline.
- A chat's setup asks where a new key is to be kept (#1485): in a file, or in the keychain of the computer where the system has one (macOS, Windows). The blueprint has a second key store for it, `keychain_credentials`. The setup offers every key store its own `can` lines let it declare an entry in (`update: [refs]`); with one, it asks nothing. A person who picks another place leaves no key in the first. The entry of a key carries the start of the project's own id: the key stores are the person's, and two projects with a chat of the same name took each other's key.
- The `readme.md` of a state folder names the files that are there: `kernel_memory.db` is listed, `web/` is gone, `bundles/` is said to exist only when you made a bundle, and it says where keys are kept.
- Canvas page (#1481, #1487): the picture of every AI chat is a living robot, the one of the app's icon: in the head of its window, column or card, in the agents list and beside the name of a message's sender. It replaces the faces. A chat's record picks its colour, `ui: {robot: lead}` (violet; `worker` yellow, `scout` green, `guard` red, `scribe` pink); without it, the icon's blue. A new installation's `lead` has the first. It shows what the chat does (idle, listening, reading, thinking, writing, using tools, waiting, asking you, trying again, failed, done, asleep) and goes from one to the next from where it is.
  - It is drawn by the page itself, in the colours of the page's skin; all robots of a page share one WebGL context. Its state is also its label for a screen reader.
  - It draws only while it moves: at rest in short bursts, asleep, out of sight or in a page in the background not at all. With "reduce motion" set in the system there is one still picture of each state. A browser with no WebGL 2 shows no robot.
- A picture in the first message of a chat reaches a model that sees pictures. On a busy
  machine the message could go out before the chat had noted what its model can do.
- Your own AI agent can set a chat up over MCP (#1479): the first question of a setup has one more answer, `Expose MCP`. It puts up one MCP agent, named in the new record field `mcp_setup_id` of the setup backend, and shows the command to connect (`fantastic mcp`, as before). That agent tells its client what this installation is, which agents there are and how to set up the chat; it may look at every agent and make the provider, and holds nothing on a key. It is off by default and goes, with its clients, when the last setup that uses it is over. An installation made before this gets the answer once the setup backend's own `create` line names `web_mcp.tools`, as the new blueprint's does.
- AI chats set themselves up in their own conversation (#1474), on the page and in the terminal UI. The new record field `setup_aibackend_id` names the backend that does it: a script, the new bundle `setup_backend.tools`, shared by every chat that names it. A new installation has a chat `lead` that begins this way.
  - It begins by itself while the chat has no `provider_id`, and when the new verb `setup` is called on the chat. The chat's provider, model and history stay; when the setup is over, the model goes on.
  - It asks for the provider, the address, the key, the model and the settings, one question at a time, and offers what the installation and the server have: every provider bundle its rights name, by its own record's fields, and the models the server lists. Nothing is made before `Apply`; then it sends the model one very short request, or says what failed and offers the step to change.
  - The button `setup` under the chat, or `/setup` typed in it, brings the setup back: it says that the chat is already set up and offers to go back or to change one part. It starts from what there is, whoever made it. After a failure the old values can be put back. A restart goes on at the same question.
  - Providers that are there already are offered first: the chat is put on one, and nothing is made. One that other chats run on is never removed, and the summary names them.
  - A chat given its provider from outside is not asked anything; a setup that was asking ends at the next message.
  - A key is never typed into the chat: it shows a command that reads the key hidden and saves it in the key store.
  - Or a coding agent of yours does it: the chat shows a text with an address on this computer. The address is the new agent `web/rest` (`web_rest.tools`, now part of the program); it may only make providers under the setup backend, and nothing with keys.
  - An existing installation keeps its tree: nothing is added to it.
- AI chats (#1475): one line under the conversation, on the page and in the terminal UI, names the AI backend and the model and shows the context in use of its limit, the tokens used since the chat began, and the share of the input its backend's cache served. What a backend does not report is left out. A chat's `reflect` and `context_status` carry `backend`, `context_status` also `model`.
- AI backends (#1476): `models` of the OpenAI-form, Responses, Ollama and vLLM backends asks the server for its list. A provider's `reflect` shows every request setting its record holds.
- Terminal views: a block of one or two rows is drawn without a frame.
- Canvas page (#1460 to #1468): each kind of agent has a view of its own, in place of its bare name. All read again when the agent changes or the page's socket is back.
  - A file agent: its folder, the paths it allows, whether it only reads, its entries. A folder opens in place, a file on the page.
  - A model provider, one view for the six backends: its address or command, its models, its settings, the store and the name of its key (never the key), and what is missing when it is not configured.
  - The skin and the background agent: what they offer, the one in use marked; a press picks one and the page wears it.
  - The kernel's root: its name, work folder and store, who keeps its records and where, its agents by kind.
  - The page's connection, the coding CLI's connection and the terminal UI's channel: what each serves and the rights it holds, by agent.
  - The canvas page: its address, a link for each canvas, the files it serves.
- For bundles with a view (#1460): `@fantastic/client/agent_view.js` is the shared base of a small view (the reading, facts, pills, sections, rights, empty and refused states). `ctx.agent.update(fields)` writes the agent's own record, judged by the page's line on it; `ctx.page.canvases()` reads the kernel's canvases.
- Fixed: the background `raymarch-rings` failed when it was picked and is drawn again (#1463).
- Canvas page (#1469): the person can open every agent of the tree. In a new installation the page's connection holds `reflect` and `watch` on the root, so on every agent, and the reads some views ask beside them: `list` on the home, the file agents and the key stores (names of keys only), `read` on the prompt file. It changes no agent by these, and no key's value comes to the page. An existing installation keeps its own lines.
- Fixed, canvas page (#1470): a cell that comes or goes no longer scrolls the others to their top. The page puts frames and columns in order by moving them, and a moved element loses its scroll place: a chat stood at its first message and stopped following. The places are read before a move and put back after it.
- Fixed, canvas page: a file view closed while the page's socket comes back logs no error for the watch it sent again.
- Fixed, static Linux builds (#1206): the checks of the grants made on the program's main thread all failed ("recursion limit reached"), so agents were no grant entities and calls were refused. The check now runs on a stack of its own where the system reports too little.
- Releases (#1206): the targets are in one file, `scripts/build/targets.json`: Linux x86-64 and arm64 (static), macOS arm64 and Windows x86-64. The build scripts, the container images and the workflows read it. Each archive holds both programs, `fantastic` and `fantastic_kernel`, with `fantastic_agent.py`, a README (version and commit) and the LICENSE; `scripts/build/release.sh` makes one, and `scripts/build/smoke.sh` tries it before CI keeps it. There is no archive for Intel Macs any more.
- Fixed, CI (#1206): the check of the server image calls agents on the page's own socket and makes its terminal on the main canvas. It called through the agent `user`, which is gone, and could not pass.
- Fixed: a disk, a keychain or a program start that does not answer holds up only the call that asked for it. The files agent, the record loader, the key store, the store of the user's folders, a terminal's pasted image, the start of a job, the token counts of a provider and the check of a new files agent's folder worked on the threads all agents share, and with a slow disk every agent stood still. They work on threads of their own now.
- Program agents (#1325): a program agent is made first and the two agents it goes through after it, one `create_agent` each, under it: it waits for them and starts and draws its view by itself when both are there. Until then its `reflect`, a call to it and its own view name the one that is missing and how to make it; the same for a line it does not hold. Before, its start failed once, its panel stayed empty and only the kernel's log said why.
- Changed, AI chats (#1333): the record field `drop_corrected` is gone and every chat does what it turned on: once a chat has answered right, its broken calls and the notes that asked again leave the model's view, and what the wrong answer said stays. Take the field out of your records and grants.
- Agents list: a click on a row lands when another control, such as a chat's input, had the focus. The press took the focus from it, the list took that for the end of the press and drew its rows anew, and the click went to no row (#1366).
- Tests (#351): every closed issue was read against the tests its row in `docs/coverage.md` names. New tests hold what none did: redirects of a write, the type of a rewritten image, the default token limit, a mail search by date, a late daily schedule, whose fault an error is, who may read a key, the start after a hard kill, two Ctrl-C in an attached terminal, a closed card after a reload, the port of a reopened folder in the desktop app, and typing in a terminal, which `src/tui/e2e/tests/canvas/E88_terminal_renderer` now bounds. 51 rows that named the wrong test or state are put right.
- Fixed, canvas page (#1366): on a phone the head of a view with lists shows the whole name. Room was kept for the view switch, which a phone does not draw, and a name was cut after three letters.
- Canvas page (#1366): the lists beside the canvas have the new look. The kernels stand over the agents in one column: one line names this kernel and unfolds the connected ones. An agent's row has its coloured face, its state and what it does; one that asks you something says so, and a line over the list counts them. One control hides both lists. The view shown alone fills the whole pane, and the agent picked in the list joins it as one piece. On a phone the lists open from a button that carries the count of open questions, and Columns is one scroll from view to view.
- For embedders (#1366): `@fantastic/client/face.js` gives a renderer the faces and the icons the page draws, and the skin has the colour `color.surface.sheet`.
- Chat on the page (#1452): a correction of a broken call folds to one line, as a group of tool calls does: how many calls were broken and whether the others ran. A press opens the text. Opened blocks are drawn in the theme's colours: a failed reply in those of an error, a correction in those of a warning.
- Canvas page (#1366): a new look, and the shipped page is the free canvas alone. Edge to edge, no lists beside it and no view switch; a cell is added by a double click on the bare canvas, where the press was. A cell has one slim head inside it: its picture, name and what it does now; its controls come under the pointer. A press chooses a cell, and a calm light follows the chosen one. Far out each cell is a card with its name. A page with no cell says how to begin. The file tree lists the canvas's agents, a hidden one marked; a double click brings it back. On a phone the cells stand one under another and the page scrolls; a double tap at its end adds. The `dark`, `day`, `ember` and `glass` skins and a background named `light`, drawn by css, are new; an idle page draws nothing.
- Canvas page (#1366): a canvas that names `sidebar_id` keeps its lists and the view switch, as an existing installation does. The blueprint's canvases no longer name one.
- Chat on the page (#1260): a question stands where it was asked, with numbered options and a field for an answer of your own, and folds to one line once answered. The line over the input counts the open ones, the cell's head says the agent asks, and Alt+N goes to the next one, then to the next asking agent, the longest waiting first. A question never takes the focus.
- Page (#1366): what comes or changes is shown by a short, calm motion; colours and layout stay as they were. Chat: a new row rises in, a sent message comes up from the field, a call whose reply lands is marked for a moment (a failed one in red), an opened group, thought or set-aside part comes in. Agents list: a new row, a changed state, a turned arrow, the switches. Canvas: a new cell, the popup, the menu, the message at the bottom. What was there before is drawn at once, and an idle page draws nothing.
- Fixed, page: with reduced motion asked of the system nothing moves; the dots of a running call and every transition still did.
- Fixed, AI chat: a sent message stays on the screen until its stored row is drawn; it was gone for a moment. A thought whose pass broke off is no longer shown as being written for ever.
- AI chats: the instructions name the optional keys of a call, `timeout`, `retries` and `id`, and the kernel's `ledger`. A model that was asked for a retry budget had no way to learn where it goes.
- AI chats: the instructions ask for the calls first and the task's state after them. Asked for the state and the next step first, a model sometimes wrote only those, and its work ended there.
- Fixed, AI chats: a bracket or mark left behind a call that ran is told to the model and no longer counts toward the three broken answers in a row that stop the work.
- Fixed, kernel: `reflect` on the root shows `ledger`, `ack_deadletter` and `cancel` to every agent that sees the root. They need no line, but an agent without one could not learn of them.
- Fixed, kernel: `reflect` on the root shows `delete_agent` to an agent that has agents under it. It may delete them without a line, but was told the verb does not exist, and a lead left its finished workers standing.
- Internal (#752, #759, #837, #1286): the coverage table has the rows of the grant model's epic and its tests, and of the end-to-end tests in containers.
- Fixed, canvas: when all cells of a view group are deleted, the page no longer asks a deleted cell for its view while the group goes.
- Fixed, agents list: a click on a row lands while agents work. The list was drawn anew between the press and the release, and the click went to no row; now the rows stay as they are while the button is down, and what changed is drawn right after.
- Fixed, agents list (#1424): a file made right after a folder was opened, or after the list was given another folder, is always shown. An older listing answered late could take it away, and a file made between the listing and the start of the watch was never told.
- Fixed, AI chat (#1424): a chat asked for its open questions while it starts names them once it read its history. It could say it has none, and an answer that came then could leave its question open until the next start.
- Fixed, terminal (#1424): a chat's panel keeps the text of a running answer, shows the newest rows and state, and an agent that finished is no longer marked as working. The panel took the copy of its own `status` read for an event and dropped the text, left out a read when one was already on its way, and nothing told it that an agent's last work had ended.
- Fixed, AI chats (#1424): when a model pauses, all it has written is on the screen. The last piece of up to 50 ms was held until the next one came.
- Fixed, canvas (#1424): a view hidden or deleted right after the page came back from a dropped connection stays so. The answer to the page's own question for the canvas's state was older and drew the view again.
- Internal (#1424): five e2e tests wait for what they read: the terminal's chat scenes, the headless start's page line, the child a `subagent` call makes, a chat's stored reply before it is taken back, and the records of a new canvas and a new terminal. The tests of a run share one copy of the program; each had its own, 8 GB written at a run's start. Two tests, the stop with a model call in flight and the call past its deadline, judge by what the kernel recorded, not by a clock that also counted the disk's syncs.
- Fixed, scheduler (#1424): after a restart a job no longer sends its message a second time while the first one is still unread. The job asked before the chat had read what it holds; now it waits for the chat's answer, and its run is not lost.
- Fixed, AI chats (#1424): a message that came just before a request was built is no longer asked about twice. The request held it already, and one more, needless request followed.
- Fixed, canvas (#1424): Stop goes away when a reply ends. When the chat's last writes took longer than a quarter of a second it stayed until the next event.
- Fixed, canvas (#1424): a chat's view shows at once that another agent folded or cleared the conversation. The chat says its state (`idle` or `paused`) once the row is stored; before, the view drew it at the next message.
- For embedders (#1424): `Kernel::tasks` has `fork_ends`, which tells the agent and the verb of each forked task that ends.
- Fixed, canvas (#698): the Python agent's starter view writes its text in the page's skin. On the day skin it was light grey on light grey.
- Internal (#928, #926, #1286, #1330, #351): the two switched-off tests are gone; the registry says why nine layout tests run in Chrome only; an agent a test's model makes gets `PATH` and `HOME` only; the kernel's load test is described as a run by hand before a release; units for four more behaviours only end-to-end tests covered.
- Fixed, canvas (#1423): of two tabs picked right after each other the second stays. The first could show again for a moment, and after a reconnect it could stay. Of several picked quickly the group keeps the last one; it could keep an earlier one.
- Terminal (#1260): a question an agent asks is shown in its chat, with its options and a field for an answer of your own, and folds to one line once answered. The line above the input says how many are open here; Ctrl-N goes on to the next, the longest waiting first. A question never takes the focus and a plain message never answers one.
- AI chats (#1436): a question answered in two places at once takes the first answer. The second is refused, and the page or the terminal says the question is already answered.
- AI chats (#1436): the end of a reply is told once the reply is stored, so a page or a terminal that reads it then always finds it. Before, a reply stored a little later could stay missing until the next event.
- Canvas (#1436): opening the rows a way back set aside keeps the line you pressed in view, and Stop no longer stays after a reply that ended while the page asked for the chat's state.
- Fixed, canvas (#1438): of two changes of one cell made at the same moment the page keeps the newer one. A hidden agent dragged onto the canvas could stay hidden until a reload.
- Internal (#65, #85, #88, #138, #423): each browser test that once failed now and then ran 20 times on Linux beside others. The one test fault found, a click on the view switch before the agents list had pushed it to its place, is fixed.
- Scheduler (#1441): a job sends nothing while its last message to an AI agent is unread; its next run moves on. A lead in a long step, paused or starting found one copy per due time. `tick_now` always fires.
- Fixed, desktop app (#1443): when another program takes the app's port, the app stops and says so. It opened its window on that port, on the other program's page. For embedders: `served` of `boot_kernel` gets a `Result`, with the reason when no page is served.
- Internal (#351): `docs/coverage.md` holds the line coverage of every crate and of the canvas page as of 2026-12-29, and the list of code no unit test reaches is new: 124 entries, 292 before.
- Internal (#929): the desktop app's window test sends a page read the driver lost once more, and starts the app without GTK's accessibility bridge, which crashed it when its bus went.
- Internal (#1286, #351): the terminal a test's model types in gives its shell `PATH` and `HOME` only; `docs/coverage.md` has a row for each of the 121 closed issues that had none; a test keeps the format check on every Rust workspace (#847).
- AI chats (#1319): `compact` asks for its summary at the end of the chat's own request, as `fold` does, so the provider's cache of the chat is used. Rows one request cannot hold are summarised in parts.
- Changed (#1325), breaking: a program agent (`py_agent.tools`) starts no process and reads no file itself. Its record names `exec_bridge_id`, the exec agent that runs the program (its `cwd`, `allowed`, `env` and `inherit_env` are the program's, and the program calls other agents as it), and `file_bridge_id`, the file agent that serves `folder`, now a path under that agent's root. `env` and `inherit_env` on the program agent are no longer read. A program agent made from the starter answers the starter's verbs from its create on: a call made while its files are still being written waits for the start.
  - A program agent made before does not start, and each call to it says which fields are missing. To repair one: make the two agents under it, the exec agent with `can: {PROGRAM: {call: [result]}}`; set both ids and `folder` in one `update_agent`; call `boot`.
  - In an installation made before, the page's "python agent" tile is refused until the lines of `web`, `canvas_ws` and `canvas_root` are those of the new blueprint.
- Fixed, exec agents: a cancelled job ends with a `job_done` like any other.
- Fixed, AI chats: a chat restarted with unread messages makes one request over them and the restart notice. It sometimes made a second, needless one.
- Fixed, canvas (#134): Shift-click in the file tree marks a range of agents too. It marked only the last one clicked.
- Internal (#1286, #837): on Linux CI runs the free end-to-end tests in the container; it holds no test's title or comments, agents a test makes for a model get no model key, and another program's tests can use a prebuilt program.
- Internal (#1424, #351): three end-to-end checks that fail now and then record what tells the page, the kernel and the test apart; units for seven behaviours only end-to-end tests covered.
- Fixed (#1420): on a busy disk, rows no longer wait for the kernel's next block of ids while the block on disk still covers them. They reached the disk up to several seconds late, and a kill in that time lost them. The kernel's own record is written ahead of the others.
- Fixed, canvas (#1418): in a narrow window, a file opened right after the connection came back stays open. An older answer of the canvas could close it again at once.
- Fixed, canvas (#1251): a terminal whose connection dropped while the page was still attaching to it shows what its program printed meanwhile. It stayed as it was until the next reconnect.
- Mail (#697): a person approves or refuses a waiting mail on the mail agent's own page, with "Send" and "Do not send". `fantastic` has the mail agent now (`mail.tools`); its page is `?canvas=<the agent's id>`. In a canvas's cell the same buttons are refused. The page is known by its socket alone, so a program on the same machine that opens that socket can approve too.
- Fixed, terminal UI: with the root agent selected it read the kernel's log without a pause, about a thousand times a second, and every read added rows to that log.
- Fixed, terminal UI (#512): the `@` and `/` palettes draw their last option; with one match nothing was shown, and "nothing matches" was cut short.
- Fixed, canvas (#222): the folders open in a file tree are open again after a page reload.
- Fixed (#1330): a refusal names an infinite or not-a-number value `float`; it said `int`.
- Internal (#1286): `e2e/in-container.sh` runs the end-to-end tests in a rootless podman container that holds neither the home folder nor the tests' sources.
- Internal (#760, #1251, #351): the check for new prose reads the terminal UI's shared crates; new end-to-end tests for the terminal's keys, small promises of the page, a missing folder, images on two more providers and a question answered from an MCP client.
- Fixed, canvas (#994): a chat view that is mounted again draws new rows, and one that went writes nothing more. The page had stopped updating until a reload.
- Internal (#923, #515): the page's logic lives in state modules with unit tests, with one end-to-end check for each control; a chat's embedded card and a canvas cell show an agent the same way, a refusal included.
- Changed (#1321): one rule prices a request in a provider's `usage` and on the chat's rows: a cache count the record has no price for costs the input price. A chat row that said "unpriced" for want of a cache price now shows a cost, and with only one of the two cache prices set, `usage` applies that one.
- Terminal UI (#1312): a chat's rows show who sent each message; the app's own notes stay as they were. In a terminal view a piece of a line may have `without: <path>`: it is drawn only where the row holds nothing at that path.
- Canvas (#1374): a path written with a line (`run.py:42`) opens the file at that line. A Markdown file opens as its source then; a line past the end is the last one.
- Canvas (#1366): a hidden part of the sidebar takes no width. Its Show button stands at the left of the title row of the part next to it; with every part hidden, one narrow strip holds the buttons.
- Internal (#760): the terminal UI's refusals and errors live in resource files, word for word, and the check for new prose in code reads its crates too.
- Internal (#1284): an e2e run with a model ends with one table of what each paid test used, and the total. With `--budget TEST/RUN` such a run ends itself: past those tokens of a test or of the run, or when a chat reads too little from the provider's cache (a request right after a fold does not count).
- Changed (#1359): an answer with text and no call ends the work. It is stored as the answer, and nothing asks again. The `done` call, the reminder after an answer with no call and the note after `done` are removed; a `done` a model still writes is reported as not a tool. An answer with no text and no call fails the pass at once: "The answer held no text and no call, so the pass failed." Stored chats are not rewritten.
- AI chats (#1401): the summary of a folded stretch is asked at the end of the chat's own request, so the model sees the whole stretch and the server's cache holds. It was written from a digest of 24,000 characters. New record fields: `summary_tokens` (1024), `summary_retries` (10, was fixed at 3) and `fold_threshold` (80, percent of the budget at which the conversation is compacted). `context_recall` folds by the same rule.
- Fixed (#1400): the result of a REST call is never dropped from a client's socket behind large frames that wait in its queue.
- Fixed (#1320): an answer cut at the output limit keeps its text: a finished call in it runs and the agent goes on; with nothing to run the pass fails and the words stay in the chat above the error. The failed `complete` reply carries them as `text`. The Ollama provider fails a cut main pass as the others do.
- Fixed (#1320): a retry of a dropped link waits what the server's `Retry-After` states when that is longer than the backoff, up to 120 s; a longer stated wait fails the pass at once.
- AI chats (#1320): `status` says `no_model` after a pass ended because the chat has no model, until one is set. A `complete` refused for want of a model says when the provider's own `model` is not used, and to set `default_model`.
- Fixed (#1321): every provider keeps its usage totals across a restart: the OpenAI, Responses, vLLM and Ollama providers write `usage.json` beside their record as Anthropic's does. `usage` shows the lifetime total and `usage_since_boot`; `reset` zeroes the saved totals. A `usage.json` that cannot be read is reported and never overwritten.
- Fixed (#1329): a link between kernels that hears nothing for 45 s counts as lost: calls in flight end with the transport error and the link is dialled again. A relay link pings the relay every 30 s. A quiet living link is kept.
- Fixed, exec (#1317): a terminal job is no longer held by a viewer that was deleted. An agent that watched a terminal, acknowledged its output and was then deleted stayed listed as a watcher, and the paused job never read on.
- Fixed, memory: AI chats: a deleted chat gives the memory it freed back to the system.
- Canvas (#1327): the card of an embedded agent has a ✕ that takes it out of the chat, also when the agent was deleted. When the agents list has no row for what the page would open on, the page starts on the list's first chat.
- Fixed, canvas (#1327): a chat's answer no longer stays out of the page when two answers end close together, or when an older read of the chat answers after a newer one. It was stored, but shown only after the next event or a reload.
- Canvas (#1260): going back to an earlier message closes the questions that were asked after it.
- Canvas (#1312): a message's sender line shows the picture that agent has in the agents list, a placeholder when it has none.
- Fixed (#1398): a picture zoomed far in is no longer drawn stretched in Safari.
- Canvas (#1399): a pinch makes a picture smaller than its fitted size, down to a quarter.
- Fixed: the terminal UI's channel file appears once the channel listens; a client that connected in between was refused.
- Internal (#1100): no TypeScript is left in the canvas page and the demo. esbuild stays only in the rebuild script of a vendored add-on.
- Fixed, exec (#1317): a terminal job is no longer held by a viewer that left. When a page that had acknowledged the job's output closed or lost its connection while the job was paused 100,000 characters behind, the program stayed blocked and the job never ended, also when something else still watched the agent. A watcher that leaves now clears the backlog until a viewer acknowledges again.
- Fixed, memory: a running pipe job no longer holds 32 MiB for its two readers (now 64 KiB each), and a job's kept output costs little more than its 256 KiB of text: a finished job that printed short lines kept up to 28 MB until it was cleared.
- Fixed, memory: files: `read` takes a file 1 MiB at a time and holds only the page asked for: a page of a 512 MB file cost over 600 MB while the call ran, and a binary file of that size was loaded whole to be refused.
- Fixed, memory: files: a watch keeps one of each disk event that waits: a file written without a pause grew the process by about 160 bytes a write, without bound.
- Fixed, memory: a monitor keeps the newest `tail` lines between two deliveries and counts the others; it kept every matching line.
- Fixed, memory: AI chats: once a pass ended, the memory it freed goes back to the system (glibc `malloc_trim`): over 700 passes of one chat the process grew by 262 MB before and by 92 MB now.
- Canvas (#1355): a message in an AI chat has "back to here". Confirmed, the conversation goes back to that message in the same chat: a running answer is stopped, the rows after the message are set aside behind one line that shows them on a press, and nothing is deleted. The chat keeps its id, its agents and its rights, and its next request begins as the earlier one did, byte for byte, up to that message. Files that were changed, jobs that ran and messages that were sent stay. A message the model reads only inside a summary cannot be gone back to; the page names the nearest ones that can.
- AI chats (#1355): `context_fold` takes a whole fold into its range, so a chat can go back to a point before an earlier rewind. A range that holds part of a fold, or a clear, is refused as before.
- Canvas (#1374): the files an agent's finished answer names open from the chat. Each path that exists, full or relative to the work folder, gets an Open button; a folder's button shows it in the file list; an answer that names two or more files gets a card of them, picture files as small pictures while the card is in view. The file opens beside the chat in a pane of 768px or more and in the chat's place in a narrower one; Back in the preview and the browser's own Back show the chat again, at the same place, with its draft. The card's files have next and previous. The agent calls nothing new: it writes paths.
- Scheduler (team #447): a schedule that is due while its own check or fire has not settled is skipped: its next run moves on and nothing is sent. A pause, an unschedule or a pause of the whole scheduler that lands while the check runs stops the fire. A check that is refused or fails is written to the history, so `history` and the view show why nothing fired.
- Fixed (team #447): a read of a scheduler's saved schedules or history that failed was taken as "nothing saved", and the next write replaced the file. A failed read is now the verb's error and nothing is written. A scheduler deleted while a check or a fire was in flight no longer gets that call written into its folder.
- Canvas (team #447): the scheduler's view has Pause or Resume and Delete on each job. Delete asks Yes / No in the row first. A control shows only when the page may call its verb.
- Fixed (#1330), found while the missing unit tests were written: a `lock.yaml` that is a link to nowhere made a start hang, and is an error now; a saved side file of which a later part could not be read was taken as whole, and a read that failed was taken as "nothing saved"; an answer to a question that was refused lost the question, and it stays open now; a call to a Python agent that was being stopped was never answered; a relayed watch of a file view left its inbox behind; a refusal of the `sqlite_store` named the full path on the host; in the terminal app Ctrl-U and Ctrl-W emptied the field and left the command list open.
- Fixed (#1330): a monitor that was unmonitored, or whose task was cancelled, before it first ran stayed in `monitors` as running for good, and no `unmonitor` removed it. A monitor leaves the list however its task ends.
- Fixed (#1251): the credential store's view missed a ref stored or forgotten while the page's connection was down until its refresh button was pressed; it reads the list again when the connection is back. A view opened while the connection was down no longer writes an error line in the browser's console.
- Canvas (#1364): the edge of the sidebar is dragged to make it wider or narrower, and the browser keeps the width. A name that is cut in a list or in a view is shown whole when the pointer rests on it; a row of the agents list shows the agent's id or the file's path there too.
- AI chats (#1363): with `repeat_check` on, the same sentence a fourth time right after itself is a loop, and the answer is asked again. Five answers in a row that say the same sentence, make the same call and get the same reply tell the agent so beside that reply; the chat goes on.
- Fixed (#1316): schedules made, removed, paused or fired at the same moment undid each other: a scheduler's change was written over the one beside it. One change of its schedules is made at a time.
- Canvas (#1353): the Markdown and the math in an agent's message are drawn, as it is written: headings, emphasis, lists and tasks, tables, links, quotes, code with highlighting, and formulas as `$…$`, `\(…\)`, `$$…$$`, `\[…\]`, an environment or a `math` fence. The preview of a Markdown file draws the same. Markup is shown as text and never run; a formula with a mistake, and what the page does not know, stand as written; a wide table, formula or code line scrolls inside the message; a copy of a message gives its source. Formulas are drawn by KaTeX 0.19.1, which the binary carries with its fonts (about 0.9 MB); the page fetches nothing from outside. What is stored and what a model reads stay as they were.
- Canvas (#1354): a message sent to an AI chat while it writes an answer stays in sight below that answer, faded, until the agent reads it. Its "Send now" stops the answer (`stop`), and the agent reads everything that waits at once. The message is stored once.
- Fixed (#1365): from the second line on, each key in the chat's input field pushed the conversation off its end, and the view stopped following: the field was made one line high to be measured. The field now grows and shrinks with its text (up to 140 px, then it scrolls) with no such moment, also when a refused message is put back into it.
- Fixed (#1360): in a chat of more than 300 rows the chat view stopped following new messages though nobody scrolled: Chrome moved it as the oldest rows left the top, which read as the reader's scroll up.
- Fixed (#1314): a message or a reply saved while a chat's history was first loading (after a start, or on the chat's first pass) never reached the model until the next restart. It is in what the model reads, once and in its place.
- Fixed (#1356): a search in a long chat held the whole `sqlite_store` for minutes, and every chat on it waited. The index is asked once for the words, then narrowed to the owner's rows: a search costs by how often its words occur in the store, not by the chat's length. `read`, `search`, `dump`, `get_bytes` and `reflect` run on a connection of their own beside the writes and see every row saved before they began; a read whose caller is gone stops. What a prune removes while a read runs has left the disk once that read has ended. Closing the stores waits for the reads and names a store that stays busy. What leaned on the one connection's order holds without it: a message saved while a chat is first read is in the chat, an agent or a provider made again under a deleted id starts clean, a fork has the rows it copied, and neither the executions' list nor a restart misses a result saved beside its read. At most 32 calls read at once; the next ones wait their turn.
- Fixed (#1357): every read of a chat (a page of `history` or `rows`, a pass) copied the whole conversation, and with many threads the process kept many such copies. The rows are shared in memory and only a changed row is copied; `history` and `rows` write entries only for the page they answer. A read that ends after its chat was deleted no longer puts the chat's rows back into memory. No verb or field changed.
- Fixed (#1358): the chat view showed "calling …" for calls that were refused beside one that ran, after the agent was done. A reply or a report that says none of its answer's calls runs any more ends the wait for all of them.
- Fixed (#1347): with `repeat_check` on, a call in the JSON or the `xml` form that opens its line and is longer than `window_chars` (5,000 characters by default) was read as prose from its second piece on, so an answer that wrote a table or a file in one was cut as a loop and asked again. What such a call carries is the call's to its own end; what follows it is checked. A loop inside a call is not looked for; `max_tokens` bounds it. Only a line's start tells what the line is. A line that opens a code fence inside a call of the `xml` form no longer turns the check off behind the call.
- Fixed (#1348): a chat with `caching: none` asks for no summary of a large reply; it folds nothing, so the summary cost a model request and stood nowhere.
- Changed (#1349): the note after an answer with no call says that only who reads the chat has the text, and asks for a text that is to reach somebody by a call (a report, an answer the instructions want in a call) in that call, whole, unless a call carried it before. `done` alone, with the text not written again, ends a finished task where nothing is left to send.
- Fixed (#1277): `history` pages give every row once. Messages that came while a reply was written stand behind it, so ids go back along the conversation; a page cut at an id lost some rows and gave others twice, and the chat view's "Earlier" never reached 0. `before` now gives the rows that stand before the one it names, in the order shown; `after` gives what is newer, the next ids in each page, and a page's rows in the order shown; a card stands in its place in the sent order.
- Fixed (#1350): a carriage return the terminal sends twice (for a program that ends its lines with `\r\n` itself; on macOS now and then for any program) counts no empty line in a terminal job's `tail`, `grep`, `printed` and `dropped`. The second one is left out of the job's `output` events and its replay; a terminal shows the same.
- Fixed (#1351): a monitor's `delivered` no longer counts deliveries its target refused when several were out at once: a monitor that never delivered anything could show `delivered: 1`.
- Fixed (#1345): an object or a list that comes as its JSON text (`"payload":"{\"type\":\"read\"}"`) is read as that object or list wherever no text is taken: an argument of any verb, a field of a record (given or on disk), the `payload` of a call frame (a socket's, a bridge's, an exec program's), a posted body, the `routing` of a model's call and, in a form whose parser takes a text there, its whole `arguments`, the item of the command line's `send`. Before, only numbers, `true`/`false` and listed words were read from a text. A text that holds no such value, or a number JSON off the wire may not hold, is refused as before, and nothing in it is repaired. A secret path that runs into a text hides that text whole; one into a call's `type` is refused, as `type` is. `fantastic send` refuses a text of JSON that names a variable (`$env:NAME`), which it fills in only in the object itself. A form of texts gives a flat argument that looks like JSON as the text it is. Lib API: `fantastic_kernel::typing::object_from_text`, `strict_numbers`.
- Changed (#1343): a `send` holds its verb and arguments beside its `routing`, `{"name":"send","arguments":{"routing":{"target_id":"notes"},"type":"read","path":"a.md"}}`; the object `payload` that held them is gone, so a call has one level less and ends in one brace less. The same for every model and call dialect, and in every text a model reads. A dialect whose own form writes arguments as texts, with no types, holds the verb and arguments in one JSON object on its wire, so a number stays a number. Breaking: a call in the former form names no verb, so it is refused, nothing is dispatched, and the refusal says where the verb goes; the calls in a stored conversation stay as they were written, and a host that keeps old conversations rewrites them once. So do the texts of stored agents: a bundle's `post_system_prompt` is written into the record at `create_agent`, and a call shown in it in the former form is the call the model writes. A verb can have no argument named `routing`. Lib API: `fantastic_ai::dialect::Call` of a `send` holds `routing` and, beside it, what was in `payload`.
- Fixed (#1341): what the `files` agent serves can be changed while a page shows it. Another `root` or `allow` in its record moves its watch: what is no longer shown is reported `deleted`, what is shown now `added`, and the agents list takes the new folder with no reload. An open folder that went and came back shows what it holds now. `create_agent` and `update_agent` refuse a `root` outside the folder it is taken from (`invalid_meta`) and say how the work folder is widened (`--workdir`, `--statedir`); before, it was taken, and every call to that agent was refused. A folder on the way to an allowed path is watched as it is listed. Lib API: `Handler::validate_in` (the check of a write that needs the running kernel), `Kernel::add_lifecycle_subscriber` is public.
- Fixed (#1339): a touchpad's pinch over a picture or a PDF opened on the canvas zooms the file, not the whole page: larger than the pane, the view scrolls and the spot under the pointer stays there. A picture keeps its zoom and its place when the file changes on disk. A PDF is zoomed by the browser's own viewer in Chrome and Firefox, by the page in Safari.
- Fixed (#1337): a click on a file's name in the agents list opens it, as its open button (↗) does, and `fit` shows what was opened; before, the click only marked the row (`select_file`, which nothing heard and is gone) and in `fit` a file opened with ↗ stayed out of sight. A file or folder that has a view on the canvas is shown in that one: no second view is made.
- AI chats (#1192): the repeat check also cuts an answer that says a few short sentences again and again in an ever new order: `repeats` sentences in a row, each already said in the prose kept (`window_chars`). No new setting.
- Fixed (#1335): a stopped kernel is freed once its host lets go of it. The kernel's own two loops (the flusher and the record writer), every AI chat's state and the kernel's MCP channel held it for as long as the process ran, so a process that stops one kernel and starts another (the desktop app at a folder switch) kept each old one. A client still connected to the MCP channel sees its connection close at the stop. `fantastic_ai::verbs::handle` gives the kernel to `provider_for` (`Fn(&Arc<Kernel>) -> Arc<dyn Provider>`).
- AI chats (#1333): `drop_corrected: true` on a chat's record leaves a wrong answer's broken calls, and the note that asked again, out of the model's view once it has answered right; what the wrong answer said stays, on top of the answer that followed it. The next request is then the one before the wrong answer plus the new messages, byte for byte, so the model server's cache holds; the rows stay in the store, and the person still sees them. Absent or `false`: they stay in the view, as before.
- Fixed: a file view on the canvas draws a picture (up to 16 MiB) and a PDF (up to 32 MiB) again, from the file's bytes and read only; since the previewer became read only (#846) it showed both as a card. The canvas's line on the project's files, and the line it gives a file view, gain `read_stream`; `write`, `edit` and `undo` stay out.
- Fixed: the file bridge's published record fields name `view` (`file` or `folder`), the field that makes a record a view of its `path`; it was accepted and never listed, so an agent reading them made a bridge instead.
- Canvas, TUI (#1290): an AI chat shows the exec jobs and monitors its own calls run, read from its own rows: the reply to a `start` or `run` it made names a running job (`job_id`), the reply to a `monitor` the monitor it filed (`monitor_id`), each with the agent the call went to; the reply to an `unmonitor` and the job's end message (`[exec job N ended]`, on any line of a row that is no reply: a `late` row, kept when the chat's chain had ended, holds it on its second line) end them; a monitor on a job that already ended is not counted. The web chat's head shows the count (`1 job · 1 monitor`); a press lists each job (id, command, run time, state, last output line: its own `status {job_id}` row, read on that agent) and monitor (what it watches, from that agent's `monitors`); a row read there that says one ended takes it off, as does a `not_found` naming the job (the agent holds it no more, as after a restart). The TUI shows the count on the chat's tree row and in its box's title, and the list on top of the chat's open view. A job older than the rows its view read is not counted, nor is any job of a chat whose view has not read its rows. Renderers gain `ctx.page.monitors(id)` and `ctx.page.jobs(id, jobId)`; the page's leg's line on `exec` gains `monitors`.
- Canvas (#1290): the chat's status row (#1250) now fills from the chat's own job calls: "waiting on job N" shows while a job its own `start` began runs, until the job's end message is in its rows.
- Canvas page: a background may be an image. The page's list (`bundles/backgrounds/list.js`) gains `images` (`{name, note, file}`, a file of the page's): the page fetches it and draws it by css on the background canvas, centred and covering, with no GL part, so nothing is drawn after it loads, even while panning. While an image is shown the GL host's clear is see-through, so a GL part draws over it. The background agent lists the images after the shaders. `halftone` is now such an image (`images/halftone.webp`, rendered once from its program), no longer a shader. The web host serves `.webp` as `image/webp`.
- Changed: a product's blueprint picks the page's stock skin and background by name. A `bundle:` entry's keys other than `bundle`, `agents` and `can` are fields of that bundle's own record, set on each agent it matches (`bundle: skin.tools` with `skin: <name>`); each is judged at the write as `update_agent` judges it (the bundle's record declares it, and the bundle's own check passes: a name its stock list lacks is refused), and a field on a bundle the shell does not register is refused. New stock looks, last in their lists (the defaults stay): the `ember` skin (a warm black page, ember and damson, painting its own backdrop) and the `halftone` background (a 2D halftone dot screen).
- Removed (#1165): every wizard and the `fantastic-setup` crate. An AI agent and its key are records (yaml) and plain verbs: a chat (`ai_chat.tools`, its `provider_id`), its provider (endpoint, model, `credentials`) and a credential store whose `backend` and `refs` are its own record's. The TUI loses its set-up page and wizard panel; the `ai` recipe goes (`fantastic [canvas] ai`, its help and docs); the shell no longer seeds the key stores' backends. The canvas: `create` makes exactly the record it is given; `spawn` only places a python starter (`bundle` required; no `saved`, no `peer_grants`); `presets` and the kept dialogs name no saved set-up; `reopen {id}` takes no `stamp`, `peer_grants` or `meta`; `add_mcp {url}` and `configure_mcp {id, url?}` take no `key`; the record loses `credential_store_id`, `file_bridge_id` and `system_prompt_file`. `web_mcp.tools` loses `credential_store_id`. The page's MCP connector asks for its endpoint only. The home store (`user_store.tools`) keeps no saved set-ups: `persist_record`, `forget_record`, `load_tree` and `prefer` go, with `saved` from its `list` reply, `dir` from its reflect, the home view's AI set-ups and `user/setups/` in the home.
- Removed (#920): the TUI tree's `t` key, which opened and closed a pane on a terminal a canvas holds, and the `term` agent the blueprint declared for it (`fantastic_host::find::terminals` goes too). The TUI's terminal pane shows the cell `fantastic run COMMAND` makes; a terminal starts the one line its record allows, and one that allows none is refused in the pane (no start of its shell).
- Changed (#1271): a product's blueprint (`seed_dir_with`) reaches the base agents by bundle, never by their ids: a top entry `bundle: <handler_module>` (a selector, never written into a record) adds its `can:` lines to, and writes its `agents:` under, every agent of that bundle an earlier blueprint wrote, under the same merge and ancestor-cap rules. Refused by name: an entry with both `id` and `bundle`, a `bundle:` that matches no agent, a nested `bundle:` entry, a field its bundle's own record does not declare. Breaking: a later blueprint's top entry naming an earlier agent's id is refused (the error points to `bundle:`); `id: '@root'` still writes its `agents:` at the top.
- Changed (#1271): a canvas page URL with no `?canvas` is refused ("the page URL names no canvas"); the page's leg `canvas_ws` holds no `reflect` on the kernel's root, nor `web` the cap of it, and an agent page takes its skin and background from the nearest canvas above its agent.
- Removed (#1271): the relay bridge's `owner_guid` (record field, `set_identity` argument and directory attribute): kernels are flat peers, and a manager keeps its own list of the kernels it uses.
- Removed (#1271): the dead `admins: [kernel]` key of the blueprint's two sqlite stores (nothing read it).
- Removed (#1271): the root's `credential_store_id`: no flow of the shell's reads a key store (the set-up flows are gone, #1165).
- Desktop app (#920): the app decides its canvas's address instead of discovering it. At each start it picks the folder's port (the one it remembers for that folder when it is free on the loopback, else a free one) and boots the folder's web host on `127.0.0.1` at that port, through the options `--port`/`--host` pass; once the web's boot settles it opens `http://127.0.0.1:<port>/<canvas page>/file/index.html?canvas=<main canvas>` (the canvas page and the main canvas found by bundle). It reads no record or file of the folder to learn the address and asks no agent: the canvas `reflect` path and its wildcard/off-loopback refusal are gone. Each folder's port is kept in the app's own data folder (`ports.json`, `{folder: port}`), written once the folder is served and at its stop; any number of app instances run at once.
- Canvas (#1271): a canvas's record names the web host that serves it, `web_id` (consumer → resource): the blueprint seeds it on `canvas_root` and `canvas_garage`, and `new_canvas` gives a nested canvas its parent's. The line follows `web_id`: `canvas_garage` holds `reflect` on `web`, and `new_canvas` gives the child `reflect` on the host it copies (the parent makes the child as itself, so its cap judges that line). A canvas reports its own URL in its `reflect` (`url`): it asks that host with a `reflect` of its own, judged by its own lines, and builds the URL from the reply: the address the host answers as, its port, the canvas page it holds and `?canvas=<id>` (`fantastic_canvas::link`); a canvas holding no line on that host reports none. The TUI's `the canvas:` line asks the canvas for that URL (its `reflect`); it finds no web host by bundle and reads no record of one for it. Breaking lib API: `fantastic_tui::canvas_agents` is gone, and `canvas_authority` and `is_wildcard` are re-exported from `fantastic_canvas::link`.
- Removed (#1271): the canvas run file `<state>/cli/canvas.yaml` `{pid, port, url}`, a copy of what the state folder already holds: the pid is the lock's holder (`<state>/lock.yaml`) and the port is the web host's record. Neither the CLI (`fantastic canvas`, `--headless`, `mcp`) nor the desktop app writes or removes it. Breaking lib API: `fantastic_home::RUN_FILE`, `fantastic_home::CanvasRun`, the probe's `Ask::RunFile` and `Answer::RunFile` are gone (an added folder's probe ends at its lock holder; in `Mode::Canvas` it asks nothing).
- Removed (#53): the Foundation Models backend (`foundation_models_backend.tools`, the `fantastic-foundation-models-backend` crate and its Swift package, the `foundation-models` feature of the tui, its blueprint lines, its CI swift test step and the `foundation_models` e2e plug). The on-device model agent lives in another app. A record naming `foundation_models_backend.tools` no longer loads.
- Canvas page (#1100): no TypeScript and no bundler. The canvas page and the demo are plain JS (ES modules); the canvas page is served as written, every file embedded by `fantastic-canvas-page` (`build.rs` lists them) and loaded natively from `index.html`, whose import map names the vendored three and xterm. A debug build serves `debug.js` with its flag true and the debug page hook; a release build serves neither. The base thin client is `client/index.js` (was `client.min.js`). Removed: esbuild and its pack scripts, tsgo, every `tsconfig.json`, the Go toolchain and its CI, flatpak and docs entries, `canvas.zip` and the `zip` dependency. The demo's `pack.sh` inlines its modules in order. The node units are `.js`.
- AI chats (#1196): `subagent {id?, name?, parent_id?, fields?, fork?, at?}` makes a child agent as a copy of the receiving chat's record (`can` included, with `fields` set instead; another `handler_module` makes that bundle's record win) holding `send` on its parent; `fork: true` also copies the conversation up to `at` (a pass boundary outside a fold, or a delivered row) or the last finished pass. The child is made under the receiving chat, or under `parent_id` (its own parent puts the copy beside it); the kernel judges the asker's `create` line over that parent and caps the child's lines by it, and a fork made outside the receiver's tree copies its rows for the asker. Replaces `fork` and `carry`.
- Changed (team usage_report): every backend's `usage` reply has Anthropic's shape. The shared counter (`fantastic_ai::usage`, the openai, vllm, ollama and responses backends) reports `input_tokens`, `cache_write_tokens`, `cache_read_tokens` (was `cached_tokens`), `output_tokens`, `prompt_tokens` and `hit_rate`, plus `by_model` and `by_agent`, each priced (or `unpriced`) at the record's `prices`. A pass's counter is scoped to its model and calling chat (`Counter::for_pass`, `usage::caller_of`); a backend's provider gets it from `complete_verb`'s `build` (a third argument) instead of making its own.
- Changed (#1149): `call_form` (`json` | `xml`, #944) is read from the agent that runs the chat, whatever its provider: only the AI record (`ai_chat`) takes it. Removed: `call_form` from every backend record (anthropic, openai, ollama, responses, vllm, foundation_models, stdio) and from their update lines in the blueprint; a backend spec made into a chat (the canvas's `create`) puts it on the chat's record. The chat sends it with each `complete` (`call_form`), where the end-of-answer reader and a prompt-rendering provider (stdio) take it. e2e: `CALL_FORM` reaches every plug and lands on the chat.
- Removed (#1125): the `web_call` wrapper verb and every `WEB_TYPES` list. A page calls an agent's own declared verbs directly, judged by the page leg's lines like any call: the page leg (`canvas_ws`) and its caps hold `call: ["*"]` on what the page draws (`canvas_root`, `sidebar`). The canvas declares its page verbs (`state`, `move`, `lock`, `hide`, `show`, `min`, `max`, `bg`, `skin`, `terminal_renderer`; `create`, `spawn` and `reopen` take `meta`); its own `renderer` is gone and the page asks the kernel's `renderer {id}` on the root. The agent list declares `tree`, `chats`, `inquiries`, `list`, `watch_path`, `unwatch_path`; a chat declares `inquiries` (its own questions); view_group's page edit is `layout {layout}`; a file view declares `kernel_reflect` and passes the bridge verbs its renderer calls on to its bridge. A folder view's `list` and `read_stream` take the bridge's path, inside the view's folder (outside is refused); `reveal` stays folder-relative. A py_agent's renderer calls the program's own verbs (`fantastic_agent.serve` loses `web=`); mcp_client's `boot` is a plain verb; kiosk agents drop `driver::web_call`. The e2e helper `web_call` is `page_call`, a plain call as the page makes it.
- Build (#599): generic reproducible-build scripts under `scripts/build/` that take the binary name: `fixed-env.sh` (a `--locked --release` cargo build in a fixed environment), `checksum.sh` (`SHA256SUMS` of the raw binary) and `verify.sh` (rebuild and compare), with the shell test `scripts/build/tests/repro.sh`. The release workflow is unchanged.
- TUI (#1026): the chat's ratatui view shows a pass's text while it streams. A ratatui paragraph block takes a new key, `append: {event, path}`: the text at `path` of each event of type `event` is drawn after the block's `lines`, the newest rows kept in view, and it is emptied when an event the view's `on` maps to the block arrives (a view whose `append` block no `on` entry names, or whose `on` maps the appended event to that block, is refused). `chat_ratatui.json`'s `live` block appends each `part_delta`'s `text` (emptied at `part_start`, `part_end`, `part_abort`, `status` and `done`) and is three rows taller; its `status` read is unchanged.
- Canvas (#1002): an exec agent's live pipe jobs show on its agent-list row (`2 jobs`) and in a head over its terminal (each job's id, command, run time, state and last output line); a scheduler's row shows its schedules and the next unpaused run (`2 schedules · next 5m`). The page reads them with the holder's own `status` and `list` and follows its job and schedule events; a PTY job is the terminal itself and is not counted. No new record field, verb or event. Renderers gain `ctx.page.jobs(id)`, `ctx.page.schedules(id)` and `ctx.page.watch(id, fn)`.
- AI chats (#860, item 2.2): no default thinking cap. A pass's cap is half its chat's `max_tokens` when the chat sets one, and none otherwise: no thinking budget is sent and the harness cuts nothing, so a chat that names no `max_tokens` is bounded only by the send ceiling (`send_timeout`, 600 s). The hidden-thinking clock (#973) follows the same cap (no cap, no clock). A chat that names no `max_tokens` gets 260000 output tokens, never above the window, with nothing added for a cap. Removed: `DEFAULT_THINKING_BUDGET` (8192). This replaces #782's default cap and the #965 line on it below.
- TUI (#871): the left pane is drawn only by the three agents' renderers, picked by bundle name (`src/tui/src/ui/left/`): the sidebar lays out its parts, and the kernel list and the agent list each draw, take their keys, clicks and wheel and give their width. The frame, the keys and the mouse no longer name the kernel list's or the tree's code. Nothing changes on screen.
- Prices on every backend (#970): `vllm_backend` and `foundation_models_backend` take the optional `prices` the other backends carry (Anthropic's shape, `{<model>: {input, output, cache_read?, cache_write_5m?}}`, USD per million tokens); a model with no entry is unpriced, never $0. Reading `prices` and pricing token counts is one module, `fantastic_ai::prices`, moved out of anthropic_backend: an unset cache price is anthropic_backend's default rate, and on every other backend a cache count with no cache price leaves the counts unpriced. A chat's assistant row `cost` gains the breakdown `uncached_usd`, `cache_write_usd`, `cache_read_usd`, `output_usd`, `saved_usd` beside `usd`, and `running`: the chat's cost since its first pass (`usd` and the breakdown over its priced passes, `priced_passes`, `unpriced_passes`), read back from the newest row after a restart. On an anthropic provider a row's cache tokens now take the default rates the provider's `usage` already used (they were unpriced). The `row` event a `watch` delivers carries the row's `cost`. The `usage` replies of anthropic_backend (total, `by_model`, `by_agent`) and vllm_backend (priced at its `model`, every prompt token at the input price) carry the same breakdown beside `cost_usd`.
- TUI (#931, #998): the file bridge and its file and folder views, and the AI chat, draw themselves in the terminal with ratatui views (`file_ratatui.json`, `folder_ratatui.json`, `bridge_ratatui.json`, `chat_ratatui.json`). The chat view lists its rows, shows the pass it is in (`status`) and sends the composer's text with `send`; the file views browse and read only (the in-terminal edit and save are gone). Removed: the TUI's own AI and files panels, `PanelKind::of` / `choose` (a panel is picked by the agent's id and its view, never by handler module), and the own-rows read of `Host::rows` (it reads the kernel's execution rows only; the open-questions page and badges that were derived from a chat's own rows are gone with it).
- Removed (#919): the anthropic provider's `usage` verb no longer takes `reset`; the counts are never zeroed by a call.
- Canvas typecheck (#915): `tools/tsgo/SHA256SUMS` pins `darwin-arm64` beside `linux-x64`, so `scripts/tsgo.sh` typechecks on an Apple-silicon Mac; `tests/tsgo_pins.test.ts` checks the manifest names both.

- AI chats (#965): one effort of ours. The chat's `effort` (`low|medium|high|max`) replaces `reasoning_effort` and `thinking_token_budget`; every request carries it (`knobs.effort`), and the helper passes (a summary, a fold, a recall's compose) send `low`. Each backend maps it in its own request: anthropic `output_config.effort` (its thinking mode stays the provider's `thinking_display`); openai `reasoning_effort` and responses `reasoning.effort` (`max` is `high`); vllm `reasoning_effort` (`max` is `high`); ollama `think` (`low` is `false`, higher `true`); foundation-models ignores it and says so in `reflect`. No effort, no native field is sent. Removed: anthropic_backend's `effort` and `thinking_budget` (no more `budget_tokens`; `thinking_display` stays), ollama_backend's `think`, the chat's thinking-budget-below-max_tokens refusal; a write naming one is refused, naming the field. responses_backend's `sampling` may not set `reasoning`. The thinking cap (#782) stays at 8192 per pass, half the chat's `max_tokens` when that is lower, with no record field (replaced by #860: half the chat's `max_tokens` when set, none otherwise). The e2e rig reads `EFFORT` (was `REASONING_EFFORT`, `THINKING_TOKEN_BUDGET`).
- Wire legs (#917): the second fence is gone. `web_ws`, `web_rest`, `ws_bridge` and `relay_connector` lose `ingress_rule`, `egress_rule` and `token_env`, the frame envelope loses `auth_token`, and a REST POST no longer reads `X-Fantastic-Auth`. Every inbound call, emit, watch and state subscription is the leg's own call, fenced by the leg's `can` lines alone; a record that still carries these fields is refused at the write. The relay's group password (`X-Fantastic-Auth` to the relay server, read from a credential store) stays. The local MCP and terminal-view channels are user-only sockets named by a hash of the state folder (`fantastic-<hash>-mcp.sock`, `…-tui.sock`, mode `0o600`, in this user's folder `/tmp/fantastic-<uid>` of mode `0o700`; on Windows a named pipe of the same name only its owner may open), with no token and no port; `cli/mcp.yaml` and `cli/tui.yaml` are gone.
- Grants (#918): a folder whose record holds a line its parent cannot hand out, or a line naming no record, is refused at load, naming the record and the line; a create checks the new child's lines the same way. Deleting an agent removes every line naming it.

- Removed: the verbs `export_subtree` and `import_subtree` (on the kernel root and on `user`), with everything that existed only for them: the engine in `fantastic-core` and `fantastic-user`, the `fantastic import` command, the TUI `/export` command, the canvas page's Export… menu item and blueprint drop-to-import dialog, the canvas `web_call` types `export` and `import`, the grant lines that named them (`user`, `web`, `mcp`) and the e2e twins E125–E133.

- Canvas phase (#842): the Home page and the home kernel are gone. Removed: the home kernel crate (with its test host), `contract/home`, `src/tui/web/home`, the canvas page's `home.ts` and `home_view` bundle and their tests, and the e2e twins E24 home, E83 home_list, E84 home_start_stop, E85 home_pages and E86 home_byo. The desktop app is one window on a running canvas: `fantastic-app [--fullscreen] [<folder> | <url>]` opens a URL as it is (a canvas on this machine), or a folder's canvas from its run file `.fantastic/cli/canvas.yaml`; it starts no canvas, and a folder with none running is an error dialog naming the folder. With no argument it asks for a folder (cancel quits). Its menu keeps the native roles and File ▸ Open Folder… (the Home's Open Recent, Close Page and View ▸ Home / 1–9 items are gone), and the `pick_folders` command and the flag's `pickFolder` go with the Home card. The `fantastic-home` model crate (the run file, the menu spec) stays.

- Canvas phase (#842): the TypeScript kernel is gone. Removed: its source tree (the in-browser kernel, its bundles, tests and build), the kernel zip the container shipped with its environment variable (container, entrypoint, smoke test), `scripts/build/ts.sh`, the CI `ts` job, `contract/agentic` (read only by the ts runner) and the e2e twin E272 serve_frontend. The canvas page is a thin client (`src/tui/web/canvas/src/client/`): one socket to its `web_ws` leg, no kernel, records, grants or routing of its own; its build chain (pinned esbuild, tsgo built from source at `89d5d5b2`, no npm) lives in `src/tui/web/canvas/{scripts,tools}`, and CI runs a `canvas` job (typecheck and `node --test` of the canvas page and the demo). The loader's `read_bundles` verb (it fed the page kernel's proxy loader) is removed. The file tree has no page side any more (the `◻` page-agent badge and the `◆ page` label go), and the demo's canvas scene shows one kernel and the thin page.

- Sidebar as three agents (#871): `sidebar` is a container of its children, the kernel list (`kernels.tools`: this kernel, then each connected kernel) beside the agent list (`agents.tools`: the agent tree, waiting questions, files; was `sidebar.tools`). Each has its own web renderer (a compiled-in ES module: the agent list's is the former sidebar renderer, the sidebar's mounts its children's renderers side by side in the order its `reflect` gives as `parts`) and its TUI view: the TUI's left pane draws the sidebar's children by type, Tab walks kernels → tree → panel → composer. The stock tree seeds `sidebar` with both lists again; a store without one has no left pane.
- Refusals (#783): an agent that holds a line on another agent, or on its parent, and is refused a verb or an `update_agent` field (`id`, `parent`, `handler_module` included) gets `not_allowed` naming it (`arg`), not the unknown-agent answer. An agent that holds nothing on the target still gets the plain unknown answer, byte-identical for an existing and a missing id; the operator is never checked. (The kernel keeps no record of who created an agent, so "covers" is the asker's lines on the agent or its parent, or its own tree.)
- AI chats (#652, #653): a `rows` or `history` reply to the chat's own model (the call comes from the chat itself) carries only the visible attributes (`row_attrs::VISIBLE`: `ts` only) on each row, not `attributes` whole; people and tools (the TUI, the canvas, other agents) still get them whole. The model's view carries no per-row `[ts]` head: the date and UTC offset are said once in the system block's environment part.
- AI chats: cache use is readable from the stored rows (#781). `context_status` gains a `cache` part: the last pass's prompt tokens, `cache_read` and `cache_write`, the render cache's `kept` and `kept_endpoint`, counts of its misses (no reasons), the thread's totals and its hit ratio. A new verb `cache_usage` gives each chat the caller's `can` lines reach (a chat it may not call `context_status` on is neither counted nor named) with its totals and hit ratio, and a grand total. The context how-to names both.
- Contract corpus (#784): the contract configs no longer put `ingress_rule` on `file_bridge` / `exec_bridge` agents, and the `sealed_by_default` scenario and requirement C23 (the removed bridge seal) are gone; `engine_smoke_bad_entry` now refuses a wrong-typed `readonly`.
- AI chats: a thinking cap per pass (#782). Every pass carries the chat's `thinking_token_budget`: the record's, else 8192 (half its `max_tokens` when that is lower); `null` on the record is no cap (the default is replaced by #860: half the chat's `max_tokens` when set, none otherwise). vllm_backend has no budget default of its own any more (was 16000). A server that cannot enforce the cap (llama.cpp, ollama, openai, responses, anthropic adaptive thinking) is cut by the harness on the stream: the thinking span is closed, the request dropped, the pass reports `stop_reason: thinking_budget`, and the chat re-asks once with an "answer now" note (a `retry` trace row); a second cut stops the turn. A llamacpp-dialect pass that carries a budget is no longer refused. anthropic_backend's `budget_tokens` (the record's `thinking_budget`) is capped at the chat's.
- Bridges (#784): `exec_bridge` and `file_bridge` lose their own ingress gate and the `ingress_rule` record field. Who calls them is the callers' `can` lines and the ancestor cap alone: a caller with no line gets the unknown answer, the same as a missing id. A record that still carries `ingress_rule` on these two is refused at the write. The web REST and WebSocket legs (and `ws_bridge` / `relay_connector`) keep `ingress_rule` as the door for EXTERNAL clients only; it never judges an in-kernel agent's call, and its denial is `{error: "edge sealed by policy", reason: "unauthorized"}` with no hint. The exec relay's refused-mail ledger goes with the gate: a call the kernel refuses never reaches the fanout. Contract requirement C23 ("sealed by default") is retired with the gate.

- AI chats: the row attributes the model sees are declared once (`row_attrs::VISIBLE`, #652): only `ts`. Every message of a request opens with its `ts` as the kernel's local time with its UTC offset, to the minute, on its own line (`[2026-11-19 21:40 +02:00]`, #653); every other attribute (`usage`, `cost`, `model`, `provider`, `parts`, `totals`, `source`, ...) stays in the store and in `rows` / `history`, out of the request. The new input is stamped when the request is built and its row keeps that `ts`, and a fold row carries its `ts` in the request that writes it, so a stored row's head is the same on every request (the prompt cache holds). The window estimate and the request's `parts` count the head.

- AI chats: one call form (#528). A `send` written without `<routing>` (a routing name or an argument directly in the call) is refused by the parser, naming the tag and showing the routing form; nothing is lifted out of the call's direct children any more, so the router's inline-only clash refusal is gone. `render_call` always writes `<routing>` + `<payload>`; the call checker's "write it as" form opens a written `<routing>`/`<payload>` into its tags; a duplicate tag inside `<routing>` or `<payload>` is shown as that tag's list. Every Rust and page-TS test, scripted e2e turn and parity family writes the routing form.

- Shared providers (#632): one provider serves many chats. Its record is its identity (endpoint, key, model, window, KV policy, timeouts) and its request knobs (`temperature`, `top_p`, `top_k`, `min_p`, `effort`, `presence_penalty`, `frequency_penalty`, `repetition_penalty`, `no_repeat_ngram_size`, `seed`, `stop`, `max_tokens`, on the vllm, anthropic, ollama, openai and responses backends): every chat on it sends with them, and two chats that need different knobs use two providers. The `ai_chat` record carries no knob. ollama's `num_predict` is the provider's `max_tokens`. The provider records lose the embedded chat fields (`output_reserve`, `system_prompt`, …); `context_window` stays. The canvas `delete` of a chat no longer deletes its provider.

- AI chats: a reply that will fold after the answer carries a `keep` call (its id filled in) the model may use to write a short summary; when the block folds, the summary stands in the context in place of the body (over 300 tokens or none: the plain anchor, as before), and `keep` alone does not count as a turn's action (#641).

- AI chats: the system block keeps the task state in general terms (no fixed template or checkmarks), and every example uses placeholders (AGENT, VERB, PATH, <title>) — no invented files, values or e2e fixture names (filler_2, "audit marker", notes.md) in the prompt.

- AI chats: the Working rules (state lines, act early, batch, verify) move to the END of the system block, where a long task brief no longer buries them (an LLM e2e run wrote no state lines with them mid-block).

- AI chats: the system block's tree primer no longer needs a `kernel_state` grant: it reads the kernel's tree and bundle ids through `Kernel::tree_ids_primer()` (no call, no gate), the same text the gated `reflect` rendered; no new verb, field or setting.
- AI chats: the system block tells the model its thinking lasts one turn and to write a few plain state lines (Goal · Plan · Facts · Ruled out · Next) before its calls, in the reply text itself (no tool, no agent), think only about Next, and not repeat calls; seen in the LLM e2e as 4–10k tokens of re-consolidation per turn.
- AI chats: the default system block gains short working rules (act early, batch independent calls, find before reading and bound output, a failed-edit rule with a three-try cap, verify before `done`, ask only when no tool can answer, a short last message), drops the contradictions ("emit calls before you deliberate", "repeat no call you have" vs folded bodies, the doubled thinking line) and trims the docs, recipients and replies text; about 2k tokens, no new verb or field; the state lines move to the head of Working with a five-line sample, Working gets one visible-text rule, an act-early trigger (read only what the request names, no docs or reflect sweep before the first real call), one answer may hold many calls, a per-item evidence line before `done`, and the optional-name sentences (scout, human, memory agent, group recipients) are dropped; the memory line loses its header.

### Added
- `E165_shared_provider` (#632): a free e2e probe (Rust lane, scripted model): two chats on one `vllm_backend` provider, each request carrying its own chat's knobs, both admitted by their creator, the provider's KV table holding both conversations, an endpoint change reaching the next request, and the provider kept when its chats go.
- `E161_typed_peer_call` (#728): a free e2e probe with a browser (scripted, no model) for #719: a `place` to a canvas page's `view_root` through `user.forward`, its geometry written as text, makes the host ask the page's `docs {of: view_root, verb: place, part: schema}` first; the page receives numbers and the cell sits at that rect; `x: "far"` is refused on the host by argument name and never reaches the page. The evidence is the page's received socket frames (CDP), the layout on disk and the cell's frame.
- Html views follow the host's skin (#698): a view is see-through (it paints no page; the host's cell, column or glass cell is its backdrop) and declares no colour or token block of its own; the page that mounts it passes its skin's token block (`mountView({skin})` in `web/page/view_relay.js`, the frame's `<style id="fantastic-skin">`) and the new one on a change (`skin(css)`). The canvas passes the view skin that goes with its skin (dark and glass take dark; day takes light); its default on the web is now `dark` (glass stays the native default). A product page takes light (the day skin) or dark from `web/page/view_skins/<name>.css` (written by `scripts/view_skins.ts`), served as `fantastic_tui::VIEW_SKINS`. `view_skins.test.ts` replaces `view_day_tokens.test.ts`: every shipped view draws with skin tokens only (no `:root` block, no literal colour, no page of its own), and the canvas mounts each with the dark view skin by default. The user store view's literal colours become tokens.
- A `reflect` or `docs` reply over `REFERENCE_FOLD_AT` (1500) tokens folds to an anchor once answered, and a `reflect` reply's `view` reaches the model as its kind and size only (#634); the store keeps both whole.
- Images in a chat (#622): a chat takes images on `send {text, images: [{path | ref}]}`; `ram_store` and `sqlite_store` gain `put_bytes {ref, media_type}` / `get_bytes {ref}` (raw bytes per caller and ref, never in `read`, `search` or `dump`); each image is decoded with the `image` crate (a dependency of `ai-core`), scaled to the model's `max_pixels` / `max_bytes` and kept in the chat's store, and the user's row carries it as an `images` part (not in `content`) with `attributes.image`; the anthropic provider's `reflect` carries `capabilities: {<model>: {images, max_images, max_bytes, max_pixels}}` (a static entry per listed Claude model that sees images, `images: false` for any model not listed, overridden by a `capabilities` setting in its params store), takes an image's bytes on the binary path and renders image parts as base64 image blocks before the message's text; the chat keeps `provider_capabilities` in its record, refreshed from `reflect` at its first turn and when `provider_id` or `model` change (written only on a change), shows the image to a model that sees them in the request where it is to and an anchor `[image · W×H · type · ~N tokens · id N]` from the next (`recall {id}` brings it back once), and a model that cannot see gets `[image: <name> · W×H · not shown to this model]`; the pair makers grant the chat `reflect` on its provider; an imageless chat sends the same request bytes as before (pinned by a golden test); the provider releases a request's image bytes on every `complete` path (taken on the build, cleared on a refusal or error) and drops those of a `rid` that never completes after the send timeout.
- `E101_provider_mocks` (#519): its chats are `ai_chat.tools` completing through the provider agent (Rust lane); `--exclude-runtime python` leaves the Python peer out of `kernel.artifact_smoke` (step 7) and `kernel.kernel_bridges` (skipped, the peer is the test), through `E2E_EXCLUDE_RUNTIME` set by `run.py`.
- The sidebar view is the one tree widget (#608), in the mock's look (day skin, every colour a token; the skin gains `color.surface.hover`, `color.surface.selected` and `color.line.selected`): the Kernels rail, the header with "Hide the tree", the title block, "Waiting for you" with its count, the agent tree with `Fold <name>`/`Unfold <name>`, a filter, and a Files switch that puts the project's folders and files INSIDE the tree under the `files` agent (live by the files agent's `watch_path`, its `files` events read through `watch`, no poll). A row click is `select {id}` (the agent's cell) or `select_file {path}` (the previews that follow the selection); the row's "↗" posts `open_file`/`open_dir {path}` and the canvas answers with its own `open`, the verb a drop makes (one function for both). The branches and folders left open are kept by the canvas page per canvas and given back when the view says `ready`, so they survive a reload. The canvas file tree cell, its verbs (`select`, `expand`, `collapse`, `reveal`) and the preview's follow are unchanged. `E158_sidebar_render` draws it in a browser. The Kernels rail's "open or start a kernel" is left out (home `open`/`start` are not read verbs).
- `E155_store_view` (#505, #508) and `E156_scheduler_view` (#507): free e2e probes with a browser (Rust lane, scripted, no model), with `_lib/host_view.py` to read the inline read-only views. E155: a real `append` shows in the canvas store view with no click, its rows counted from `tables.rows`. E156: a real `scheduler.tools` job (create, schedule, tick, unschedule) shows in the scheduler view with its run and last result.
- `E153_launcher_seed` (#555) and `E154_headless_port` (#580): free e2e probes (Rust lane, scripted, no model). E153: each kernel mode seeds a fresh folder from the launcher, a one-shot command writes nothing, and a test-only embedder (`examples/embedder.rs` of `fantastic_tui`: the launcher plus one YAML blueprint, public API only) run with `--statedir` far from the cwd leaves its records in the state folder and the live `list_agents` and nothing in the cwd or the work folder. E154: `--headless --port N --host` takes the recorded `web` onto N, a restart reuses N, and a port-less `web` picks a free port once.
- `E152_payload_routing_name` (#528): a free e2e probe (Rust lane, scripted model) that a routing name in `<payload>` (a `title` the verb documents) reaches its target while the routing `title` only labels the call, and the inline form of the same call is refused; the how-to's `reflect` example is written in the routing form. `E13_deadletter` (#568) gains a Rust-lane part: on a `sqlite_store` ledger a dead letter survives a kernel restart and the lead finds it in its ledger and resends it.
- `E151_fold_more` (#556, #532): a free e2e probe (Rust lane, scripted model) for the rest of the fold cycle: a folded thought recalled by id is whole and refolds, the large `exec` `run` and `file` `list` replies fold like a read reply, `caching: none` folds and marks nothing, a person's `context_fold` stands in the next request and a large reply still folds after it, and the bytes before the cache mark never change. `ThinkingVllmMock` moved to `e2e/mocks/vllm.py` (E119, E140, E141 use it).
- Export (#563): `export_subtree` reads a folder bundle's files from the state folder (`<state>/bundles/<name>/`), not from `<work>/.fantastic`; the README and the E63/E64 test READMEs name the prompt and mcp config files by their new place.
- Home (#563, 5/5): the registry's `path` is the state folder. Open Folder runs `fantastic canvas --statedir <folder>/.fantastic` with the picked folder as the working directory; the probe reads the root record's `workdir` (`Ask::Workdir`) to start a listed row and to name an unnamed one (a row with no readable record and no picked folder has no name). `Registered::display_name` takes the work folder, `Event::Open` carries `Opened {path, workdir}` (on the intent wire still one string), `Effect::Spawn` has a `workdir`, `HomeOs::spawn` takes both folders, and the home kernel's seed records are `@state` relative.

- A row keeps what it knew about itself in one `attributes` map (#618, #619): every row `save_history` writes carries `attributes.ts` and `attributes.source` (the sender; for an assistant row, the chat); the assistant row carries `usage` (`input`, `output`, and `cache_read` / `cache_write` when the provider has them: Anthropic does, and its `complete` reply names them), `model` and `provider` (what served the pass), `cost` (`{usd, prices}` from the provider record's `prices`, or `{unpriced: true}`: never 0), `parts` (the request's pieces as a delta against the chat's previous request, a full checkpoint on the first request, after a restart or a compaction and every 50 requests, each with a `digest`) and `totals` (bytes per part, requests, fold / recall / refold counts so far). A map over 8 KB (parts aside) is refused at write. `history` and `rows` return `attributes` whole. Only `ts` is rendered into a request (#652); no other key of it is, or counts toward a window.
- `--statedir DIR` and `--workdir DIR` on the UI, `--headless`, `canvas` and `mcp`, and `send --statedir DIR` (#563, 4/5): the state folder (default `<workdir>/.fantastic`) and the work folder (default the current dir) are told apart; the root record keeps `workdir` (a running kernel refuses a change), and `fantastic_tui::state_dir_of(argv)` is the launchers' one derivation. Breaking lib API: `seed_dir` / `seed_dir_with` take the state folder (a launcher calls `seed_dir_with(&state_dir_of(&argv)?, …)`), and `boot_kernel` takes the state and the work folder. The local channels (`mcp`, the shared terminal view) are a loopback port with a token on every OS, found through `{pid, port, token}` files `<state>/cli/mcp.yaml` and `tui.yaml` (mode 0600; no unix socket files), and the canvas run file is `<state>/cli/canvas.yaml`.
- Views reach the canvas as `view.bytes`: the bundle watcher watches through the root loader's discovered store (no `bundles_watch` bridge), `refresh_views` puts the view file's text (`{{agent}}` replaced) in the instance's `view.bytes`, and the canvas reads no file and no longer watches its own page bundles (#563, 3/5).
- `prompt.md` and `.mcp.json` live in their bridges' own folders (`root: @self`; the AI's `system_prompt_file` is `prompt.md`, the leg's `mcp_config_file` `.mcp.json`), and `<state>/readme.md` is rewritten at every boot with the live paths, the work folder, how to reach the kernel and the main agents (#563, 2/5).
- An anthropic provider keeps its usage (total, by_model, by_agent) in its own params store too (#547): a `usage` setting row, written when a request ends and on `usage_reset`, read on load when `usage.json` is missing; `usage.json` stays.
- `E150_chat_provider_split` (#519): an e2e probe (Rust lane, scripted provider) for the chat and its provider apart: the local split, a swap of the chat's `provider_id`, the grants refused by name, and a provider on another kernel; the base e2e (E99, E22, E23 and the parity families) make their AI as a provider plus a chat.
- `ram_store` and `sqlite_store` `append` emits `appended {table, id}` for each new row (#508), so a store view refreshes on a write; a refused append emits nothing.
- The sidebar (#608): the canvas's left column is the `sidebar` agent (`sidebar.tools`, seeded under the root on a first run), whose `reflect` returns its html view: the kernels, the agent tree with each chat's state, what waits for the person, and the project's files, drawn from reads on other agents (a view's `calls` as an object). It replaces the canvas's file-tree sidebar and its `tree` view verb; a folder seeded before it has no left column.
- `reflect` takes `handler_modules` (#605): a list of handler names; with `tree` `all` or `ids` only the agents whose `handler_module` is listed come back, as a flat `tree` list, and an agent outside the list is not asked. A value that is not a list of names is refused `bad_arg`.
- `boot_kernel` / `stop_kernel` in `fantastic_tui` (#580): a host that runs the kernel in its own
  process boots one folder (after `seed_dir_with`) with the stock bundles plus its `Extra`s, an
  optional web port and bind, and gets the running `Arc<Kernel>`; `stop_kernel` ends it in the
  kernel's order (pages, drain, store close, lock release). The modes and the embedder run ONE
  boot (`kern::host::boot_all`: boot, the canvas when asked, the grant watch) and ONE stop; the
  MCP channel and the share socket stay the modes' own. `--headless --port N --host ADDR` is
  accepted and sets the recorded `web` before it listens (no `web` record: refused, the kernel
  stopped and the lock released); a recorded `web` with no port (and no `--port`) picks a free port once, records it
  and reuses it, in every mode.
- AI core `status` reply carries `inquiry_from` (#597): the askers of the inquiries the agent has received and not yet answered, sorted, each once (the operator as `operator`), ids only, in every `status` reply. No new verb or grant.
- `KeyReader::read_fields(endpoint, names)` (#596): the credential reader returns the named
  fields of one ref (in the order asked, an absent or empty one an error naming the field,
  never a value), through the one store read, host pin included. `KeyReader::read` (the
  `api_key`) and the relay connector's password read are callers of it.
- Public helpers for programs that extend the kernel (#594): `fantastic_kernel::error_text(reply)`
  (the `error` of a verb reply as text, `: {message}` appended), `Kernel::exists(id)`,
  `fantastic_kernel::grants::union(into, from)` (merge two grant maps, never narrowing),
  `fantastic_ai_core::is_ai(kernel, id)` with `is_ai_handler(kernel, handler)`, and
  `fantastic_ai_core::USAGE_KEYS` (the four usage key names, written by the anthropic backend
  from it). The private copies in the CLI crates are gone; they call these.
- `sqlite_store` in the headless Rust kernel (#432): the durable memory store moved from
  the CLI product into the lib (`fantastic-sqlite-store`) and is registered in the
  `fantastic_kernel` binary; the file is the record's `path` (config), and a stop
  folds the WAL into it after the last flush. Aligned with Python's: the readme is
  byte-identical, `path` is clamped through symlinks, `prune keep` and digit-string
  refs behave like Python's, a non-JSON row is refused whole, and the catalog kind is
  `sqlite_store`. Shared conformance now covers the rest of ram_store's scenarios and
  `contract/memory_store/cases.json` four more; e2e `E136_sqlite_history_restart`.
- `await_set` / `await_cancel` (#426): one wake for a set of agents. A lead sends
  `await_set {ids, timeout_s?, label?}` to the kernel and is woken ONCE — when every
  named agent has sent it a message of `type: report` (the signal #424's `report`
  sends), or at the timeout — with `{wait_id, label, done:[{id, state, result}],
  missing, timed_out}`; those reports are held, not delivered one by one. The wait
  is a row and survives a restart; `await_cancel {wait_id}` drops it and releases
  what it held. Rust first, Python twin (`kernel/_await.py`).
- Export a subtree, completed (#268): the kernel root answers `export_subtree` like
  `user` (one engine, `fantastic-core` / `kernel_state`), the export now writes an
  html view's body as `<id>/view.html` and a folder bundle's files as
  `bundles/<name>/…` (marked `# code:` in the blueprint), the TUI has
  `/export <path>`, and a canvas cell's right-click menu has "Export…".
- The canvas's own file tree sidebar (#148): the file tree fused into the canvas page,
  fixed to the viewport's left edge and beside the zoomed world, so a zoom or a pan
  never moves it. Zoom far out and drag files, folders and agents from it onto the
  canvas: each lands at the drop point, at any zoom (the drop is converted to world
  coordinates). The sidebar and the tree cell draw and drag with one panel
  (`files/tree_panel.ts`); the tree cell stays as the extra kind, a folder dropped on
  the canvas opens a tree rooted at it. A `‹`/`›` button collapses the sidebar, and its
  open state and tree state are kept per canvas across a reload. Its verbs are reached
  through the root view: `tree {verb, path | agent}`, which the root view alone answers
  (any other view refuses it, `bad_arg` on `view`). On a wide screen the canvas sits
  beside the sidebar (its margin is the sidebar's width, so nothing is covered); a
  narrow screen opens it as an overlay, when asked. Its tree is the project folder's
  view (#150), bound on the bridge as the tree cell binds its folder, so every read goes
  through that view agent; dispose lets it go.
- The fantastic server: a headless container image of one canvas (#158), for
  Docker and Podman (rootless), amd64 and arm64, from
  `ghcr.io/aisixteen/fantastic`. Debian 13 "trixie"; the same
  `fantastic` binary as the `.deb`; non-root uid 1000; state on the volumes
  `/home/fantastic/.fantastic` and `/work`; tini as PID 1; SIGTERM stops it in
  order. `fantastic canvas --host ADDR` is the bind address it needs (`127.0.0.1`
  unless named; the container names `0.0.0.0`). It sets only the listener (the
  record's `bind`): the Host guard keeps its loopback identity, so a `0.0.0.0` bind
  admits `localhost`, `127.0.0.1` and `[::1]` on its port, and the canvas opens at
  `http://localhost:<port>/canvas_page/file/index.html`. A LAN address binds and
  admits itself. CI builds both architectures and smoke-tests them under Docker and
  rootless Podman (`os/ci/container_check.py`); `publish-container.yml` pushes the manifest
  by hand, from a green full run, with GITHUB_TOKEN.
- File and folder agents: thin view agents over the file bridge (#150). A file or a
  folder is an agent shipped in the `file_bridge` bundle, scoped to one path.
  `open_view {kind: file|folder, path}` on a `file_bridge` returns the view of that
  path, making it if none exists, so one path is one agent (a second open is the
  same agent, `created: false`). A file view reads, writes (`if_match`) and watches
  its file (`changed`); a folder view lists, reveals a path inside it and watches its
  entries (`added`, `changed`, `removed`). A view reaches its bridge as itself, for
  its own path only: its entry in the bridge's `callable_by` names the bridge's verbs
  it needs and carries its path (`file:<path>`, `folder:<prefix>`), and the bridge
  refuses a path outside it, as well as the view. The bridge pushes a view only the
  changes under its path, so the view is never a kernel watcher of its bridge. An
  entry with no single scope token refuses that caller in full. Python is the
  reference; the Rust `fantastic-file` and the Swift `FantasticFile` ports match it.
- Canvas: a file or folder dropped on the canvas (and the view's `open` verb) makes
  or reuses its agent and places its view. The preview is the file agent's view (its
  reads, saves and live changes go through the agent); the file tree rooted at a
  folder is the folder agent's view. Two views of one file share one agent and one
  watch. A cell saved before this is bound to its view when it mounts, and waits for
  the page's grant on that view first, which the host announces on the state stream
  (`granted`, or `grant_refused` with why) once it writes the grant; a refusal is shown
  in the cell, which stays open.
- CLI (TUI): the file panel shows the agent it selects by what the agent is. A file
  agent is a viewer and editor (`e` edits, Ctrl-S saves against the version read, Esc
  leaves and discards unsaved edits); a folder agent is a live tree (it re-lists when
  its entries change). Both arm their view's relay with the view's own `watch`. Picking
  a file in a folder, or at a `file_bridge`, opens it as its view (`open_view`) and
  selects that agent, as the canvas does. A file longer than one page is not opened
  for editing (a save writes the whole document), and a save keeps the file's final
  newline as it was. A `file_bridge` itself browses its root as before.
- A view answers its own verbs: `docs of=<view>` lists the view's table (file: read,
  write, watch, reflect; folder: list, reveal, watch, reflect), not the bridge's. A
  view's `reflect` says whether its relay is `watching`. The bridge's `read` reply
  carries `newline`.
- E123 `file_agents`: the kernel contract the views stand on, over the packaged
  python, rust and swift kernels: one agent per path, refusals that make no agent,
  a file view's versioned write, a folder view's scope and reveal, a view's relay
  armed once, and the relay's events over the ws face: a file view's `changed` after
  an on-disk edit, a folder view's `added` and `removed`. The harness declares the
  view ids it watches at boot (`open_view` takes a chosen `id`, see below).
- `open_view` takes an optional `id` for the new view, so a caller can declare it up
  front. The id is taken only when it is free: another agent's id, a view of another
  path, or a second id for a path that already has a view is refused (`exists`).
- The bridge holds a VIEW caller to its own path. A view's verb that reaches the
  bridge (`read`, `write`, `list`, `watch_path`, `unwatch_path`) is refused there
  outside the view's path (a file: that file; a folder: itself and what is under it),
  as well as by the view. Python, Rust and Swift.
- A view's relay drops a bridge event whose kind is not `added`, `modified` or
  `deleted`, and logs it; it no longer relabels such an event as a change (Python,
  Rust and Swift). The Rust disk watch reports a file the watch had not seen as
  `added`, whatever the platform named the event.
- Canvas: a cell that serves a file or folder view releases its path when it unmounts,
  and a view the state stream reports removed releases every path it serves. A path
  is served while a cell holds it.
- A file's or folder's disk change is judged by the disk as it is now: a batch that
  reports a removal and a spurious creation for one unlink reads as `deleted`
  (Python and Rust `file_bridge` watchers).
- Drag from the file tree onto the canvas (#134, #135). The tree's rows drag
  together: Shift-click selects a range, ⌘-click (Ctrl-click off macOS) adds or
  drops one row. An agent row drops its cell back on the canvas (shown again, or
  moved when it is already on the view, never duplicated); a file drops a
  `preview` pinned to it; a folder drops a file tree rooted at it. Several items
  land around the drop point, one slot each. The view's new `open {path | agent,
  x?, y?}` verb does the same for an AI. The drop highlight is the skin's accent
  tint. A tree can start at any folder (`root` on its cell). E90 `tree_drag`
  drives a drop with a DataTransfer (CDP drags are not reliable). Clicking a
  row with ⌘/Ctrl no longer focuses the agent on its canvas: it toggles the
  selection.
- A live file tree, a previewer and an editor on the canvas, replacing the agent
  tree. The `file tree` cell shows the project folder (`.fantastic` highlighted;
  `.git`, `node_modules`, `target`, `dist`, `__pycache__` hidden), lists a folder
  when it opens and watches it while open, so files made, changed or removed on
  disk show without a reload; every agent is a folder in it, with its badge, status
  and name. What the old agent tree did on a plain click (view a page agent, show or
  open a host agent's cell) is now a double-click, ↗ or Shift+Enter; a click selects. The `preview`
  cell follows the tree's selection or is pinned to a path: highlighted text
  (followed live), rendered Markdown, images, PDF, a size card for a binary file,
  paged `read_stream` for a large one, and an agent's own live view. Text files up
  to 1 MiB can be edited and saved with ⌘S / Ctrl-S against the version read; a
  change on disk under unsaved edits is a loud conflict (reload, keep mine,
  compare), never merged, never overwritten silently. Both are page agents with
  verbs an AI drives them by (`select`, `expand`, `collapse`, `reveal`; `open`,
  `pin`, `unpin`, `mode`, `edit`, `save`, `revert`). New skin tokens
  `color.syntax.*` and `color.tree.fantastic`. (#106)
- The view's `terminal_renderer {name?: auto | webgl | dom}`: `auto` draws
  terminals with xterm's DOM renderer in WebKitGTK (the app on Linux, GNOME
  Web) — known by the shell's flag or the user agent — and with the shared
  WebGL renderer everywhere else; switching is live. The e2e probe E88
  measures keystroke → render latency per renderer, in Chrome and, on Linux,
  in WebKitGTK.
- Installers for the desktop app, built and verified by CI (`installers.yml`,
  from the binaries a green CI run tested) and signed by hand by the
  maintainer: a notarized DMG (macOS, Apple silicon), a signed NSIS installer
  (Windows x64), and a `.deb` with a GPG signature (Linux x86_64: Ubuntu
  24.04+, Debian 13+), attached to the GitHub Release;
  `installers.yml -f check=vX.Y.Z` verifies the published ones. No AppImage:
  distro WebKitGTK can't be relocated without patching it; a Flatpak is
  planned (#82). `release.yml` names its CI run in the notes.
- The desktop app (`src/app`, Tauri 2): it hosts the home kernel in-process and
  shows its Home page in one window, with a native backdrop (Liquid Glass or
  vibrancy on macOS, Mica on Windows 11), native menus and shortcuts from the
  home's menu spec, and Open Folder, drops and Finder/Dock opens as intents. One
  app per home; quitting shuts the kernel down in order and leaves the canvases
  it started running. `--fullscreen` runs it fullscreen with no decorations.
- The `home` agent's `menu` and `focus` verbs and its `menu_spec` stream.
- The `fantastic-home` crate: the fantastic manager's model and ViewModel, pure
  (no OS, no I/O, no clock), the base of `fantastic home`.
- `fantastic-home-kernel`: the manager of your fantastics as a library the
  desktop app hosts in-process. A minimal kernel in the fantastic home dir (its
  own sqlite store, a loopback web host, no exec, files or AI) whose `home`
  agent lists, opens, starts, stops, registers and removes fantastics, keeps its
  open pages and selection across restarts, never lists its own folder, emits
  its state and serves a list page. Every OS call is in `home/sys`. A running
  row stays running through missed canvas answers until the 3rd in a row
  (about 6 s), so a loaded machine does not drop every open page's canvas.
- `fantastic __ctrl_break <pid>` (Windows): a hidden helper that stops a canvas
  running in another console.
- Python kernel: `sqlite_store`, a durable memory store. It answers exactly what
  `ram_store` answers, from one SQLite file, so an AI agent's conversation and
  folds, the execution ledger, dead letters and named-call dedup survive a
  restart with no dump and inject. Same schema as the CLI's rust store.
- `contract/memory_store/cases.json`: shared memory-store cases that python and
  rust replay against both of their stores.
- AI agents: `context_forget` compacts an agent's own store. It deletes the rows
  its folds already summarise and every superseded `view` row (with
  `include_cleared`, everything before the last `clear` as well), keeps every
  fold, and leaves the next prompt unchanged.
- Skins: the canvas draws every colour, radius, font family, shadow and motion
  value from design tokens (W3C 2025.10), compiled in the page. A `skin` page
  agent picks the skin per backdrop and takes skins an AI writes (`schema`,
  `get`, `add`, `use`). Two stock skins, `dark` (today's look) and `glass` (for a
  native vibrancy backdrop). `fantastic readme skins` documents the schema.
- The Home screen the home kernel serves, as a canvas view bundle (`home_view`):
  your fantastics with live status, start, stop, open and remove; one live page
  per open fantastic, kept across restarts; a nav pill and the shortcuts mod+0,
  mod+1–9 and mod+W; Open Folder through the shell or a path field. The Home page
  keeps its own records in `<home>/app/`.
- The reskin contract: the `home` protocol, documented in
  `fantastic-home-kernel/docs/home.md` and served by `docs of=home`;
  `contract/home/cases.json`, replayed by the Rust agent and the TS client;
  READMEs for Rust shells of `fantastic-home` and `fantastic-home-kernel`; a
  one-file example client at `list.html`. A non-Rust shell talks to a running
  app's port.

### Fixed
- The canvas view's `place` keeps the given x, y, width and height on the page (#728): it wrote the cell's rect before the cell, so the page's refresh (started by that write) pruned the rect as a removed cell's and placed the cell around the centre at 480×320; the rect is now written after the cell, as `open` does (#148).
- The canvas read-only views (store, scheduler, credentials) no longer read again for the echo of their own reads (#507): the kernel mirrors every call to a watcher, so the first event of a scheduler started an endless list/history loop that closed the page socket.
- A `vllm_backend` or `ollama_backend` provider reads what its record leaves to the server (model, max_tokens, context_window, kv_slots) before a `complete`, the verb an `ai_chat` uses on it (#519); before, only `send`, `inquiry` and `context_recall` did, so a chat through a record without `max_tokens` failed its turn. `anthropic_backend` already did.

- The store views (canvas and TUI panel) read the real `dump` reply, `{tables: {rows, fold_refs}}`, so per-owner counts show (#505).
- Role agents (a meta bundle over a backend or `ai_chat.tools`) are listed by `reflect handler_modules` under their base again, and count as AI agents for the reach, the row watch and the rows reader (#605).
- fantastic-exec-bridge: the monitor end-delivery unit test waits on the delivery and the monitor leaving, not on fixed sleeps (#65, #92)
- ai-core `rows` test (`rows_is_a_view_of_what_the_agent_holds`, #65, #91): the paging test now waits until the turn's head has settled (all four rows, the nudge pass's answer included) before reading its two pages, so a row appended by the nudge pass can no longer make the pages disagree with the total. Rust and Python twin; 200/200 local runs.
- exec_bridge test `test_flow_control_pauses_the_reader_until_acked` (#65): after the pause the test now waits until the viewer holds exactly the chars counted as unacked (every in-flight output emit delivered) instead of draining for fixed 50 ms rounds, so ConPTY's late opening sequences can no longer be mistaken for output that flowed while paused.

### Changed

- The terminal UI makes an AI as a provider plus a chat (#518): `make_ai` (canvas `spawn` / `create` / `reopen`, the set-up page's write, the wizard, `ai BACKEND`) creates the provider `<id>_provider` (the backend, its endpoint, models and key) and the chat `<id>` (`ai_chat.tools`, `provider_id`, the model, store and prompt fields), the chat granted `complete` and `watch` on its provider and the provider admitting the chat alone; a chat refused deletes the provider just made, and `delete` takes both. `ai BACKEND` re-points the provider. The prompt-file stamp and the AI panel are the chat's; a provider gets the generic panel.
- The AI chat has its own html view (#609): `ai_chat.tools` returns `view {kind: html, bytes, calls}` from its `reflect` (the html is compiled into `fantastic-ai-core`, plain JS, day look), and the canvas draws a chat from it, so an AI chat opened from the tree or `place {backend_id}` shows the new view (a provider agent shows its reflect card). A view's `calls` may be an object `{<agent id> | "*": [verbs]}`: its own agent's verbs, plus READ verbs on other agents (the chat reads and answers its inquiries on `user`); the canvas grants the cell exactly those. A list keeps its meaning. The chat cells the setup wizard and the `chat` kind of `place` make still use the TS chat view, which holds the settings button.
- The canvas has a `day` stock skin (#608, #609), the default on the web (black and white glass over a light dotted page; colour only for state); `dark` stays a stock skin, `glass` stays the native default. A node test keeps the `:root` block of each shipped html view equal to the day skin.
- An agent's kind is its handler name (#605): the AI checks (`is_ai`, `is_ai_handler`, `ai_check`, the page's `isAi`, `is_web`, `is_canvas`) are removed; the row watch, grant holders, prompt stamp, set-up catalog, AI panel, export port kinds and the page's chat view and badges compare the record's `handler_module` with the names they need, and no longer read `memory_store_id` or a name suffix.
- Boot (#580): in the terminal UI and `canvas`, a refused grant watch (`reach::start`) now stops
  the boot like in `mcp` mode (it was a note); in `mcp` mode the grant watch now starts before
  the MCP leg is made. A refused canvas now stops the kernel at once, before the UI's runners
  spawn.
- The app's fullscreen flag is `--fullscreen` (renamed; the old flag name no longer parses) (#475). The server container's
  files are in `container/server/`, and the installers carry the app's `.deb` only.
- CI runs only by hand: a push to a `fix/**` or `feat/**` branch no longer
  starts the units. Ready branches are batched into one temporary
  `ci/batch-<n>` branch and run once.
- The home kernel serves the Home at `home.html` and the list page at
  `list.html`.
- On Windows, canvases start in a hidden console of their own and stop through
  a short-lived helper, so no console window flashes and a canvas from an
  earlier session stops too.
- Home layout v2: everything fantastic keeps for a user lives under ONE
  directory, `~/.fantastic/` (`FANTASTIC_HOME` still overrides it), in groups:
  `app/` (the desktop app's home kernel), `fantastics/` (the registry),
  `user/setups/ai_agent/` (saved AI set-ups, was
  `~/.config/fantastic/agents/ai_agent/saved/`), `user/keys/` (was
  `~/.config/fantastic/agents/ai_agent/keys/`), `user/credentials/` (the
  credential_store `file` default in python, rust and swift, was
  `~/.fantastic/credentials/`) and `logs/` (canvas launch logs on every OS, was
  `~/Library/Logs/Fantastic`, `$XDG_STATE_HOME/fantastic/logs` or
  `%LOCALAPPDATA%\fantastic\logs`). The home kernel's folder is `<home>/app`,
  its workdir and its state dir (was `<home>/.fantastic/app`, with its state
  in `<home>/.fantastic/app/.fantastic`). The home was `~/.config/fantastic`.
  Nothing moves by itself.
- Every runtime's disk bootstrap refuses a workdir whose `.fantastic` is the
  fantastic home: `<dir>: its .fantastic is the fantastic home (<home>) — run
  fantastic in a project folder`.
- Rust kernel: the state dir is a boot option, `StorageMode::Disk { workdir,
  state_dir }`. `BootstrapOptions::daemon` and `one_shot` keep
  `<workdir>/.fantastic`; `daemon_at(workdir, state_dir)` names another. The
  on-disk format is unchanged.
- The canvas theme panel uses the canvas palette and gains a Skins section. AI
  agents made before this release call the skin agent once their cell is
  reopened.
- CI: a failed unit suite stops the run before the e2e. The e2e runs only once
  every unit job passed and every binary built; the builds still run alongside
  the unit tests (`build.yml`'s `binaries` call, then its `e2e` call).
- CI runs the unit suites only by default (a bug fix, titled `ci · units`). The
  release binaries and the e2e run on request (`-f e2e=true`, titled
  `ci · full`): for a completed phase or a release. `release.yml` publishes only
  a green full run.
- CI: a push to a `fix/**` or `feat/**` branch runs the unit suites by itself
  (`ci · units`); a newer push to the same branch cancels the older run. Every
  other run is still started by hand.

### Removed

- The canvas setup wizard and the TS chat (#609): every chat is drawn by the html view its `reflect` returns; a chat's provider and model are set by `update_agent` (`provider_id`, `model`). The action popup has no AI agent or kept-chat tiles, and `place` no longer takes `kind: chat`.
- The Swift kernel runtime (`src/lib/swift`): its kernel, bundles, CLI and
  unit suites, its e2e and contract runners, the CI `swift` job,
  `scripts/build/swift.sh` and the container's swift runtime (#53). The host
  runtimes are Python (the reference) and Rust, plus the TypeScript browser
  kernel. Apple's on-device model stays: the Foundation Models bridge
  (`FantasticFMCore` + `FantasticFMBridge`) is now a Swift package with no
  dependencies inside the rust `fantastic-foundation-models-backend` crate,
  built and linked on macOS by its `build.rs` — which no longer fetches 23
  Swift packages to do it. v0.0.6 is the last release with the Swift kernel.
- Theming (#482): one look stays, the default theme `canvas` and the default skin
  (`dark` on the web, `glass` in the app's window). The view's `theme` verb, the
  canvas theme agent's themes (`themes`, `use_theme`, `add_theme`, `delete_theme`,
  `restore_themes`), the skin agent's `list`, `use`, `add` and `delete` and its
  `skins` / `user_skins` fields, and `around`'s `theme` argument are gone, with
  the panel's Themes and Skins sections (the popup entry "canvas theme" is now
  "backgrounds"). The phone column is no longer a theme: a tab under 768px wide
  draws the one column, any other the free canvas, a fixed rule of the view; its
  state stays in `layout_mobile`. A stored `theme`, `user_themes`,
  `hidden_themes`, `skins` or `user_skins` is ignored, and a user theme's
  `layout_<name>` is pruned.

### Fixed

- Import a blueprint, the new ids and the refusals (#269): `fantastic import` and the
  canvas drop now name the ids they made (the verb replies `ids` as a map; both read a
  list, so `imported 3:` and the toast `imported ` ended empty), and the command prints
  a refusal as `refused (<reason>): …` and exits 1 (the kernel marks the call `errored`,
  so the raw reply went to stderr). New e2e: E130 `import_twice`, E131 `import_refusals`,
  E132 `import_cli`, E133 `import_drop`.
- A file dropped on the canvas (#134) opens its preview where it was dropped: the
  layout rect was written before the preview cell existed, and the page's refresh
  pruned it, so the preview landed on a free spot near the centre. The rect is written
  after the cell (`openFile`, `openDir`).
- Home on Windows: both running canvases flipped to unverified and reloaded at
  once (#79). A registry entry whose folder or `fantastic.yaml` failed to read
  (a transient sharing violation) vanished from the list for that look, which
  dropped its verification; the read is now retried, and a read that still fails
  is a registry problem that keeps the rows as they were. A running row whose
  look failed (its guid, lock or folder read) is ridden out for the same two polls
  as a missed canvas answer; a clean answer still shows at once.

- S4: the desktop app's shell flag (`__FANTASTIC_SHELL__`) reaches the canvas
  on macOS and Linux too: it is set in every frame, so the canvas (a frame of
  the Home page) knows its webview and backdrop; only the top frame gets
  `pickFolder`. Before, Tauri's main-frame script reached subframes on Windows
  alone.
- S3: the desktop app's opaque window (Linux; Windows without Mica) no longer
  flashes light on open: the window and webview start in the dark skin's page
  colour, so the boot page's transparent body is never the webview's white.
- exec_bridge (python, rust, swift): a monitor always ends with one delivery
  headed `job ended`, even when nothing waited any more, and `monitor` refuses a
  job whose end already went out (flaky on Windows, #64).
- The lockfile no longer pins the yanked `yoke-derive 0.8.3` (now 0.8.4).
- AI agents: fold summaries no longer leave the view once the next prompt is
  rebuilt from the view array. Each new fold records its place (`anchor`), so it
  is placed even when its members are not in the rows being rendered; a store
  written before the field renders as it did.
- AI agents (rust): a fold whose place cannot be known no longer panics inside
  the turn. It fails the turn loud, as python does: `status done` with
  `reason: error` and the message, then a raised `ValueError`. Swift and rust
  now print the offending id the way python does.
- e2e `canvas.ai_cell` S8 (#74): the step waits for the cell's fold notice
  (`context folded`) and answers the `context_recall` side call in its own shape.
  It used to wait for `context compacted`, which only showed because a fold
  dropped out of the next view (the bug above). With that fixed, every S8
  compaction is a fold, and a recall made due by the folds took a turn's queued
  mock reply.
- The desktop app on Linux shows its canvases again: its window's navigation
  filter admits the running canvases' ports. WebKitGTK sends their frames
  through the same check, which refused them (a regression from #77).
- home: a canvas that fails to start says why. The row reads `it did not start
  — <error>`, the launch log keeps the error, and `--fullscreen` prints a new problem
  once on stderr.
- Canvas terminal: after a re-attach, flow control counts each character once,
  so the unacked count no longer reads low and output is not sent past the
  limit.

## [0.0.6] - 2026-10-18

The model-free e2e is green on Linux, macOS and Windows CI runners — 0.0.5's
known issue is closed. The AI cell's pill staying on "thinking" after a stop
(the other 0.0.5 known issue) was the test mock's race, not the cell.

### Changed

- README: release, crates.io, platform and roadmap badges, and a Roadmap section
  (the public board and its four milestones); no links to private repositories.
- CONTRIBUTING: outside contributions are not accepted; bug reports are welcome
  as issues, security problems through private vulnerability reporting.

### Fixed

- canvas terminal: a ▶ start no longer drops what the program wrote before
  the start's reply named its job (a shell's first prompt on a slow host) —
  it is drawn and acked, as an attach already did.
- canvas terminal: keys reach the program in the order typed — one `write` in
  flight at a time, what is typed meanwhile sent next, whole. The host runs
  each call as its own task, so a line and its Enter could arrive swapped.
- `fantastic canvas` dev watcher: a spawned bundle's folder is watched BEFORE
  it loads, and its own `added` event reloads nothing — that event, late on
  Windows, restarted the instance the spawn had just made, mid-call. A
  hand-made folder, or one made again after its removal, still loads.
- Windows realpath: a file replaced or deleted while it is looked at (an
  atomic save over `agent.yaml`, a cell's folder removed) resolves to the
  volume's `\$Extend\$Deleted\` — taken as missing now, so its parent is
  resolved and the name joined on; and the `\\?\` the OS hands back is dropped
  unless the path without it resolves elsewhere. A record being saved or
  forgotten "escaped" its root (`persist_record` / `forget_record … escapes
  root`, canvas cells under load). A refused clamp now prints both paths.
- `fantastic` key store: storing a key waits for `user`'s grant on a store
  made a moment ago (the first key, its mode just chosen) — a loaded machine
  refused it (`user may not call 'set' on credentials`).
- e2e: the reference dev surface serves with its own `serve.py` (`-m
  http.server` reverse-resolves its address before it says it listens — a
  macOS runner stalled there); a TUI shot waits for a settled screen (300 ms
  unchanged, at most 3 s — ConPTY hands a redraw over in pieces); a click
  waits for its target to be SHOWN, not only present (a stopped terminal's ▶
  is in the DOM hidden until its attach); the AI-cell mock answers the
  runtime's no-call reminder `done` at once, so it never takes the next step's
  reply (S4, S5, S11); prompt_file checks the turn that answers its message; a
  cell deleted between a listing and its read is skipped; the Swift
  scheduler-batch test waits for its fires to be recorded before its directory
  is removed (it left `fantastic-schedbatch-*` behind).
- e2e: a cold Chrome is given 30 s to attach; the reference surface's log
  panels keep each job's lines (a first line could land before the job was
  named to them) and its status follows the run's own job (a build's late
  exit read as the run stopping); the hover-cost check compares the best of
  three interleaved samples (one each measured a shared runner's noise).
- CI: the Windows e2e runs one test at a time; a failed canvas test prints
  every page wait that ran out, when, and where the host's log stood.

## [0.0.5] - 2026-10-17

### Added

- Windows (x86_64): the `fantastic` CLI, the rust kernel and the python kernel
  run on Windows. Every OS call lives in the crate's (package's) `sys` module,
  one file per OS family: the workdir lock (`LockFileEx`), owner-only files
  (a protected DACL), exec_bridge jobs (Job Objects, ConPTY terminals, a
  peer-verified loopback control socket), the console, Ctrl-Break as SIGTERM.
- GitHub Release archives for five targets: macOS arm64 + x86_64, Linux musl
  x86_64 + arm64, and `fantastic-x86_64-pc-windows-msvc.zip`, with
  `SHA256SUMS`.
- CI (`.github/workflows/ci.yml`, started by hand — `gh workflow run ci.yml
  --ref <branch>`): every runtime's unit tests on Linux, macOS and Windows, the
  five release archives, and the model-free e2e on those very binaries, each
  OS's suite as three parallel shards. `release.yml` (by hand, on a `vX.Y.Z`
  tag) publishes the archives of a green CI run on the tagged commit.
- e2e: `E2E_ARTIFACTS=<dir>` runs the suite on prebuilt binaries
  (`e2e/build.py` writes them); unset, it builds from source. `--shard i/n`
  runs one slice of the selection.
- README: for an AI agent — which archive to pull, how to verify it, and doc
  mode (`fantastic` off a terminal, `fantastic readme [key]`).
- user home store: `register_home_folder` / `name_home_folder` keep a
  fantastic's folder in `<home>/fantastics/`; `fantastic canvas` writes
  `.fantastic/cli/canvas.yaml` while it serves.

### Changed

- exec_bridge (python, rust, swift): a PTY `start` with neither `command` nor
  `args` runs the record's whole `shell` line (`$SHELL -l` under
  `shell: "login"`); the canvas no longer sends `-l`.
- exec_bridge: the OS's required environment (`SYSTEMROOT` on Windows) reaches
  every job, whatever `inherit_env` says.
- A loader's reflected `root` and every path on the wire are `/`-separated on
  every OS.

### Fixed

- The part splitter's stop is terminal in every runtime (a chunk fed after a
  stop opened a new part).
- python: on Windows, stdin is a terminal only if it is a console (`NUL` read
  as a tty and started a REPL).
- rust: a dangling link's target resolves through its existing part (an 8.3
  short path compared unequal with its long form).
- rust (Windows): a path another thread was saving at the same moment kept its
  `\\?\` prefix and was refused as escaping its root (a canvas save lost).
- canvas: a terminal re-attached after a page reload keeps its one-row shrink
  at least 150 ms, so a full-screen program on Windows (ConPTY) repaints.

### Known issues

- The model-free e2e is not yet green on CI's runners: on Windows several
  canvas probes time out (page, terminal and wizard steps run ~50× slower than
  on a desktop), and a few probes race the slower Linux/macOS runners too. Unit
  tests pass on all three OSes, and every archive is built by CI.
- canvas: an AI cell stopped under load can keep its phase pill on "thinking"
  after the stop (the turn is stopped; the next message answers).


## [0.0.4] - 2026-10-16

### Added

- crates.io package `fantastic` (`cargo install fantastic --locked`), generated by
  `scripts/build/crate.sh`: the CLI and every crate it links as modules of one
  package, with the canvas page embedded prebuilt (no Go at install time).
- ts kernel: secret marks on send items (call rows and inbox mirrors show
  `[secret]`; the ws bridge carries the marks both ways).
- `ram_store` (python, rust, swift): an (owner, name) index, so a fresh
  execution name no longer scans every stored call.
- e2e: the no-model `kernel/` group (E110–E122) on python, rust and swift;
  canvas runners use `$FANTASTIC_BIN` when set.
- exec_bridge (python, rust, swift): a monitor whose `notify` refuses a delivery
  logs it and emits `monitor_dead`.
- cli: `sys` module, terminal zoom click and input box, cell min/max.

### Fixed

- rust drain: a dropped caller's future settles its ledger entry `cancelled`.
- scheduler (python, rust, swift): history appends are serialized per scheduler.
- swift `<call>` parser: searches bounded to the call being parsed (no longer
  quadratic over the completion).
- cli: a panel edit redraws its cells (views carry the panel's content hash).
- exec_bridge (python, rust, swift): an `output` replay clears the PTY ack
  backlog, so a reloaded viewer no longer leaves a terminal paused for good.
- persistence (python, rust, swift): removing an agent before its first write no
  longer deletes its directory.
- swift: the on-device model's context size is read once (it blocked the pool);
  stream part assembly is linear.
- cli: terminals draw only PTY bytes.

### Removed

- The GitHub Actions workflows.

### Changed

- Docs and comments: general prose only (no dated tags, attributions, tracking
  ids or downstream project names).

## [0.0.3] - 2026-10-15

First release of the `fantastic` CLI: prebuilt binaries for macOS (arm64,
x86_64) and static Linux (musl, arm64, x86_64) with `SHA256SUMS`;
`cargo install --git` from a clean checkout. The repository moved to
`aisixteen/fantastic`.

### Added — kernel and protocol (python, rust, swift, ts)

- Array-only batch `send` with per-item outcomes, unified refusals and an
  execution ledger: caller-named executions, `retries`, dead letters
  (`ledger`, `ack_deadletter`), correlation PIDs and one int64 id space.
- Call security: a two-sided, deny-all call gate (`can_call` + `callable_by`),
  identity from dispatch only, `$self` / `$parent` / `$subtree` grant keys, the
  read side (`watch`, `state_subscribe`) gated; the minimal access model
  replaced identity switches and secret machinery.
- Memory stores: the kernel keeps no conversation; every message and execution
  row lives in a memory store agent (`ram_store`; `sqlite_store` in the CLI).
  The row state event announces each row, gated per reader.
- `docs` verb (oneliner and detailed tiers), per-instance verb docs, root
  `env`/`version`/`runtime` reflect fields, kernel-instance guid,
  `kernel_start` / `shutdown_agents` / `kernel_stop` lifecycle verbs.
- Folder bundles (`bundles/<name>/bundle.yaml`) with the `py_agent` base and
  `reload_bundle` / `read_bundles`.
- Declarative `static_loader`; `credential_store` (secrets by ref; file,
  keychain, env backends); secret values marked on a call, kept by no record.
- `mcp_client`: a remote MCP server as an agent, its tools as per-instance
  verbs (protocol 2026-07-28 plus the initialize-era versions).
- `exec_bridge`: the one process edge — commands and PTY jobs, `$SHELL`
  discovery, monitors (early stop of long jobs), tail/grep of a job's output.
- `file_bridge`: sealed by default with a deny-all `allow` list and running-dir
  clamp; text verbs with `patch_text_file` as an atomic multi-file transaction;
  `read_stream` / `write_stream` / `pump` over raw-byte frames.
- Bridges: `cloud_bridge` replaced by `relay_connector` (relay-kernel router,
  `X-Fantastic-Auth`); io_bridge converged across all four runtimes; one binary
  body per frame.
- web: loopback bind with an Origin guard; event-driven hosts and schedulers
  (no idle wakeups).

### Added — AI (`ai_core` and backends)

- RAW prompt-and-parse tool calling with `<call>` tags (no JSON on the model
  path, no provider tool API); a call checker with compiler-style reports;
  calls inside thinking do not dispatch.
- Backends: `vllm_backend`, `responses_backend` (OpenAI Responses API),
  `anthropic_backend`, `foundation_models_backend` (swift FMCore, linked into
  rust through a C ABI), alongside `ollama_backend`.
- Context protocol: compaction by folds sized by context share, `context_recall`
  folding an over-budget head, `context_clear`, a fixed fold-summary budget.
- Human-loop `inquiry` between agents; system prompts from a file through a
  `file_bridge_id`; record-level `system_prompt`; token usage on `done`.

### Added — CLI and canvas

- The `fantastic` CLI runs the rust kernel in process; `fantastic mcp` is the
  coding-CLI entry point (`.fantastic/.mcp.json`); `fantastic send` / `readme`.
- The browser canvas replaced the browser View: AI agent tiles, terminal cells
  (xterm WebGL through one shared context), themes, the AI set-up wizard,
  saved set-ups, headless `fantastic canvas`.

### Changed

- Kernels reorganized under `src/lib/*`; the kernel host binary is
  `fantastic_kernel`.
- The ts library is the base kernel only; the canvas page lives in the CLI
  project.
- Shared contract corpus (`contract/`) and shared e2e scenarios run on python,
  rust and swift.

### Removed

- `durable_memory` (memory is plain files through `text_file`), `apple_kvs`,
  the swift UniFFI compat surface, `ledger.json`, the rust/swift `get` system
  verb, base64 on the wire, the unreleased container images.

## [0.5.5] - 2026-06-06

First release under AGPL-3.0-or-later.

### Changed — License

- **Relicensed from Apache-2.0 → AGPL-3.0-or-later.** Both this repo and the
  Apple client are now AGPL-3.0-or-later — one product family, same author. The trademark
  carve-out is retained (now framed under AGPL §7): the "Aisixteen Fantastic" /
  **AISIXTEEN** marks are not licensed, so a fork must rename.
- **This binds future versions only.** Releases already published under
  Apache-2.0 — **v0.4.0, v0.5.0, v0.5.1, v0.5.2, v0.5.3, v0.5.4** — remain
  Apache-2.0 for anyone who received them. The relicense applies from the next
  release onward.

### Added

- Community-health files: `SECURITY.md`, `CONTRIBUTING.md`, `NOTICE`,
  `CITATION.cff`, issue + PR templates.

### Removed — Backward-compat (alpha; no BC kept)

- The `return_readme` reflect alias (all four runtimes + producers); `readme`
  is the sole flag. Cross-runtime reflect parity stays byte-identical.
- Duplicate AI `say` events (per-tool-call + 429 retry path); structured
  `status` events stay. The TS-consumed `queued`/`done` events are kept.

---

> Earlier releases (v0.4.0 – v0.5.4) predate this changelog; see the GitHub
> Releases page and git history.
