// THE PICTURE OF AN AGENT, DRAWN (`face.js` says what it is): the icon of its kind, or a chat's robot, and the badge of
// how it does. The box keeps its robot over every change, so it goes from one mood to the next.

import { stand } from "../bundles/robot/stand.js";
import { badgeOf, faceClass, icon, kindOf, ringAt } from "./face.js";

/** The box of a picture: the icon of `handler`'s kind; a chat's robot comes over it. */
export function faceBox(handler, chat) {
  const face = document.createElement("i");
  face.className = faceClass(chat);
  face.innerHTML = icon(kindOf(handler).icon);
  return face;
}

/** Draw into `box` the picture of the agent named `name`: its `handler`, whether it is a `chat`, its `state`; its robot's
 *  colour and mood, once they are known; `of`: the agent's id, whose robots on the page move as one; `near`: what a pointer comes over to wake the robot. */
export function drawFace(box, { name, handler, chat, state, robot, mood, of, near }) {
  const key = `${handler} ${chat}`;
  if (box.dataset.drawn !== key) {
    box.dataset.drawn = key;
    box.replaceChildren(faceBox(handler, chat), document.createElement("i"));
  }
  const [face, badge] = box.children;
  const { cls, sign } = badgeOf(state);
  if (badge.className !== cls) {
    [badge.className, badge.textContent] = [cls, sign];
    badge.style.setProperty("--sd", ringAt(Date.now()));
  }
  if (chat && robot !== undefined) stand(face, { skin: robot, mood, name, of, near });
}
