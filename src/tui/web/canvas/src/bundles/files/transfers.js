// THE PAGE'S ONE QUEUE OF FILE PIECES (#1521). A picture, a PDF and a long text come over the same socket as every
// other answer and event, and that socket sends in one order: what is asked for stands in front of all that
// follows. So every file read of the page asks for its pieces here, a few at a time for the whole page, and each
// read with pieces left has its turn after the others'.
//
// HOW MANY ARE OUT AT ONCE follows the line. A fast line far away needs many (100 MB/s over 100 ms carries 10 MB at a
// time), a slow one few (2 MB/s: 200 KB); more than it carries only waits in front of the rest. A piece that comes
// back about as quick as the quickest one found the line free: one more may be out. One that took longer stood in
// a queue: as many fewer as it took longer. What was learned is forgotten when no file is read any more.

/** The bytes of one piece: 33 ms of a line of 2 MB/s. */
export const PIECE = 64 * 1024;

/** The pieces out at once: at the start, and at most (4 MiB, half of what the web host queues for a page). */
const FIRST = 4;
const MOST = 64;

/** How much longer than the quickest a piece may take on a line that is free, in ms. */
const SLACK_MS = 60;

export class Transfers {
  /** the reads with pieces to ask for, the next one first: {still, left: [{ask, done, fail}], broken} */
  #turns = [];
  #reads = 0;
  #out = 0;
  #may = FIRST;
  #quickest = Infinity;

  /** A file is read by `work(get)`. `get(asks)` sends each of `asks` at its turn: their answers in order, null for one not
   *  sent because `still()` was false by then. */
  async read(still, work) {
    this.#reads += 1;
    try {
      return await work((asks) => this.#get(still, asks));
    } finally {
      this.#reads -= 1;
      if (this.#reads === 0) {
        this.#may = FIRST;
        this.#quickest = Infinity;
      }
    }
  }

  #get(still, asks) {
    const left = [];
    const answers = asks.map((ask) => new Promise((done, fail) => left.push({ ask, done, fail })));
    if (left.length > 0) this.#turns.push({ still, left, broken: false });
    this.#next();
    return Promise.all(answers);
  }

  #next() {
    while (this.#turns.length > 0 && this.#out < this.#may) {
      const turn = this.#turns.shift();
      if (turn.broken || !turn.still()) {
        for (const p of turn.left) p.done(null);
        continue;
      }
      void this.#send(turn, turn.left.shift());
      if (turn.left.length > 0) this.#turns.push(turn);
    }
  }

  async #send(turn, { ask, done, fail }) {
    const out = (this.#out += 1);
    const asked = performance.now();
    try {
      const answer = await ask();
      // only whole pieces are compared: a file's last one is shorter
      if (answer?.["bytes"]?.length === PIECE) this.#learn(performance.now() - asked, out);
      done(answer);
    } catch (e) {
      turn.broken = true; // the read fails as a whole
      fail(e);
    } finally {
      this.#out -= 1;
      this.#next();
    }
  }

  /** A piece sent as one of `out` came back after `took` ms. */
  #learn(took, out) {
    this.#quickest = Math.min(this.#quickest, took);
    if (took - this.#quickest <= SLACK_MS) this.#may = Math.min(MOST, this.#may + 1);
    else this.#may = Math.max(1, Math.ceil((out * this.#quickest) / took));
  }
}

/** The page's: it has one socket. */
export const transfers = new Transfers();
