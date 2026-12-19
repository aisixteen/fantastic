// THE ▶ PRESS AND THE RE-ATTACH TAKE TURNS (#1108). After a host restart the page's
// socket comes back and the terminal attaches again (`status`, the live job or STOPPED);
// a ▶ pressed in that window raced it: the attach's `status`, asked before the press's
// `start` ran, said "no job", put the STOPPED overlay back over the started job, and the
// next ▶ did nothing (a job was held). Now one runs after the other, in the order they
// came: a press during an attach starts once the attach has drawn the cell, and an
// attach after a press sees the job the press started.
//
// A press the dropping socket CUT OFF (its `start` answered `transport_error`) is kept
// and pressed again once the cell is attached on the new socket, unless that attach
// found the job running (the `start` did reach the host). Pure: the view binds it.

/** Whether an answer is the page's socket cutting the call off (`ws.js`'s CUT). */
export const cutOff = (r) => r?.reason === "transport_error";

/** The press and the attach of one cell, one at a time. */
export function turns(io) {
  let turn = Promise.resolve();
  // the `run` of the press the socket cut off, pressed again after the next attach
  let cut;
  const inTurn = (fn) => {
    const t = turn.then(fn);
    turn = t.catch(() => {});
    return t;
  };
  const press = async (run) => {
    if (io.running()) return;
    if ((await io.start(run)) === "cut") cut = run;
  };
  return {
    press: (run) => inTurn(() => press(run)),
    attach: (again) =>
      inTurn(async () => {
        await io.attach(again);
        const run = cut;
        cut = undefined;
        if (run !== undefined) await press(run);
      }),
  };
}
