// A CHAT'S ROBOT AS ITS PICTURE: wherever a page shows who a chat is (its head, the agents list, a sender's line), its
// robot stands there. `stand(box, …)` puts one into `box` or tells the one there; a box kept over a redraw keeps its
// robot, which goes on from where it is. A box that left the page needs no word: the stage lets its robot go.

import { MOODS } from "./moods.js";
import { mountRobot } from "./robot.js";

const standing = new WeakMap();

/** The robot of `box`: its colour, its mood; `still`: one picture that never moves; `name`: whose it is, for a reader
 *  that sees no picture (without it the robot is an ornament beside a name); `near`: what a pointer comes over to wake it;
 *  `of`: the id of its chat, whose pictures move as one; `list`: this one stands in the agents list (`robot.js`). */
export function stand(box, { skin, mood = "idle", still = false, name = "", near = box, of, list = false }) {
  let r = standing.get(box);
  if (r === undefined) {
    const canvas = document.createElement("canvas");
    canvas.className = "robot";
    canvas.dataset.part = "robot";
    canvas.width = canvas.height = 1;
    box.appendChild(canvas);
    const now = { canvas, name, mood };
    const told = (m) => { now.mood = canvas.dataset.mood = m; says(now); };
    r = Object.assign(now, mountRobot(canvas, { skin, mood, still, told, of, list }));
    standing.set(box, r);
    if (!still) near.addEventListener("pointerenter", () => { if (canvas.isConnected) r.wake(); });
  }
  r.name = name;
  r.canvas.dataset.skin = skin;
  says(r);
  r.wear(skin);
  r.feel(mood);
}

function says({ canvas, name, mood }) {
  if (name === "") return void canvas.setAttribute("aria-hidden", "true");
  canvas.title = `${name}: ${MOODS[mood].label}`;
  canvas.setAttribute("role", "img");
  canvas.setAttribute("aria-label", canvas.title);
}
