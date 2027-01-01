import { view } from "../../client/vm.js";
import { tok } from "../skin/css.js";
import { mountFlow } from "./flow.js";

// THE BACKGROUND'S VIEW: `el` (the page's background canvas) says what is drawn
// (`data-background`). A GL source is the `canvas:bg` part of the ONE shared GL scene, made on the
// first source drawn (`gl()` resolves the GL host; `glNow()` is it when it is made); an image
// and the light are the canvas's own css background, behind whatever the GL host draws (its clear is see-through
// while an image is shown). The light moves (`flow.js`) where the browser can draw that cheaply; else it is the css
// light, still. The unmount.

export const BG_PART = "canvas:bg";

const spot = (path, size, at) => `radial-gradient(${size} at ${at}, ${tok(path)} 0, transparent 100%)`;

/** THE LIGHT (#1366): four pools of the skin's own colours over its page colour: what is seen until the moving light is
 *  drawn, and where it cannot be. */
export const LIGHT = [
  spot("color.light.a", "46% 54%", "96% 0"),
  spot("color.light.b", "50% 60%", "0 100%"),
  spot("color.light.c", "42% 40%", "66% 108%"),
  spot("color.light.d", "40% 44%", "30% -8%"),
].join(", ");

export function mountBackground(el, vm, { gl, glNow }) {
  let installed = "", flow = null;
  const still = () => {
    flow = null;
    el.style.background = LIGHT;
  };
  return view(el, vm, (bg, m) => {
    const { background, source, image, light } = m.shown.value;
    bg.dataset["background"] = background;
    if (light) flow ??= mountFlow(bg, still);
    else if (flow) flow = flow();
    bg.style.background = light ? (flow ? "" : LIGHT) : image === "" ? "" : `center / cover no-repeat url("${image}")`;
    if (source === installed) return;
    installed = source;
    if (source === "") {
      glNow()?.removeView(BG_PART);
      return;
    }
    void gl().then((h) => {
      if (installed === source) h.installPart(BG_PART, source, { agent_id: BG_PART });
    });
  });
}
