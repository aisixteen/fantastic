# E358 `free_canvas` — the shipped canvas page

The blueprint's own canvas names no left column, so its page is the free canvas alone (#1366). Three chats on a stub model and one hidden panel are placed on it. A real Chrome opens it wide (1400 x 900), then narrow (390 x 844).

Wide:

1. no agents list, no kernels list, no view switch; every shown cell is drawn, its head says its name;
2. a press on a cell's head chooses it, and it alone;
   2b. a press on the head of a cell that lies over another leaves both as they are, docked into no group;
3. two chats ask the person (one of them twice): each head says it asks, each chat counts its open questions over its input, and no question takes the focus;
4. Alt+N goes to the next open question of the chat, after its last to the next asking chat, and round again; a digit answers the question it is at;
5. zoomed far out every cell is a card with its name, zoomed back it is its view again;
   5b. the canvas dragged until the last chat is past the window's edge: its field takes the keyboard and is brought into view by the camera, the canvas itself does not scroll;
6. a double click on the bare canvas opens the popup; the picked file tree stands where the press was, and is the chosen cell;
7. the tree lists the canvas's agents, the hidden one marked; a double click on it brings it back;
8. with every cell hidden the canvas says how to add one.

Narrow: the cells stand one under another as wide as the page, each with its head; the page scrolls to its end, where a double tap opens the popup.
