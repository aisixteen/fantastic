import { effect, untracked } from "../../client/vm.js";
import { FILE_ENTRY, historyStep, poppedStep } from "./canvas_state.js";

// THE BROWSER'S OWN BACK CLOSES THE OPENED FILE (#1374). While a file is open (from a chat's Open button or from
// the file list) the browser's history holds ONE entry more, at the same address: the browser's Back (Safari's
// swipe) steps off it, and the page closes the file as its preview's Back button does. The rules are
// `canvas_state.js` (`historyStep`, `poppedStep`); this binds them to the window.
//
//   a file opens                  one entry is pushed; another file opened in its place keeps that entry
//   the browser's Back            the file closes (`vm.back()`)
//   the page closes the file      (its Back button, a pick elsewhere, its view deleted) the page steps off the entry
//                                 itself, so no dead entry is left
//   a reload with a file open     the entry is still there and no file is open: the page steps off it at once, so
//                                 the next Back leaves the page as it did before the file
//   a step forward onto it        no file is open there: stepped off again

/** Keep `win`'s history in step with `vm.opened` (the canvas's view-model: `opened`, `back()`); returns its end. */
export function mountFileHistory(win, vm) {
  const history = win.history;
  const onEntry = () => {
    const s = history.state;
    return s !== null && typeof s === "object" && s[FILE_ENTRY] === true;
  };
  const open = () => untracked(() => vm.opened.value !== null);
  // the page's own steps back that have not landed yet: the history is put right when the last one does
  let leaving = 0;
  const sync = () => {
    const step = historyStep(open(), onEntry());
    if (step === "push") history.pushState({ [FILE_ENTRY]: true }, "");
    else if (step === "back") {
      leaving++;
      history.back();
    }
  };
  const popped = () => {
    if (leaving > 0) {
      if (--leaving === 0) sync();
      return;
    }
    if (poppedStep(open(), onEntry()) === "close") vm.back();
    else sync();
  };
  win.addEventListener("popstate", popped);
  const off = effect(() => {
    vm.opened.value;
    if (leaving === 0) untracked(sync);
  });
  return () => {
    off();
    win.removeEventListener("popstate", popped);
  };
}
