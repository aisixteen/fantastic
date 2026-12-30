// THE KEY TO THE NEXT QUESTION (#1260): in the chat the person is at while it has one more, then in the next agent
// that asks, the longest waiting first. A DOM binder: who is next is `canvas_state.js` `nextAsker`.

import { isNextKey, nextAsker } from "./canvas_state.js";

/** Listen for the key on the page: `heads()` (id -> what its view says of it, with its `next`), `at()` the agent the
 *  person is at, `go(id)` takes them to another. Returns the way out. */
export function onNextQuestion({ heads, at, go }) {
  const next = () => {
    const now = heads();
    const here = at();
    if (now.get(here)?.next?.()) return;
    const id = nextAsker(now, here);
    if (id === null) return;
    go(id);
    now.get(id).next?.();
  };
  const key = (e) => {
    if (!isNextKey(e, e.composedPath()[0]?.closest?.(".xterm") != null)) return;
    e.preventDefault();
    next();
  };
  window.addEventListener("keydown", key);
  return () => window.removeEventListener("keydown", key);
}
