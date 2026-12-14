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

/** What a press's `start` came to: started, refused (the cell says why), or cut off by the socket. */
export type Started = "started" | "refused" | "cut";

/** Whether an answer is the page's socket cutting the call off (`ws.ts`'s CUT). */
export const cutOff = (r: unknown): boolean => (r as { reason?: unknown } | null)?.reason === "transport_error";

export interface TurnsIo {
  /** the cell's attach (again: after a reconnect) */
  attach(again: boolean): Promise<void>;
  /** start the program for a ▶ press (run: ▶ run types the last command) */
  start(run: boolean): Promise<Started>;
  /** whether a job of this cell is held (running) */
  running(): boolean;
}

export interface Turns {
  /** the human's ▶ (`run`: the ▶ run button) */
  press(run: boolean): Promise<void>;
  /** attach the cell (`again`: the socket came back) */
  attach(again: boolean): Promise<void>;
}

/** The press and the attach of one cell, one at a time. */
export function turns(io: TurnsIo): Turns {
  let turn: Promise<void> = Promise.resolve();
  // the `run` of the press the socket cut off, pressed again after the next attach
  let cut: boolean | undefined;
  const inTurn = (fn: () => Promise<void>): Promise<void> => {
    const t = turn.then(fn);
    turn = t.catch(() => {});
    return t;
  };
  const press = async (run: boolean): Promise<void> => {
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
