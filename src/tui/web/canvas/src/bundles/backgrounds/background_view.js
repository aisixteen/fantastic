import { view } from "../../client/vm.js";

// THE BACKGROUND'S VIEW: `el` (the page's background canvas) says what is drawn
// (`data-background`), and the source is the `canvas:bg` part of the ONE shared GL scene, made on
// the first source drawn (`gl()` resolves the GL host; `glNow()` is it when it is made). The unmount.

export const BG_PART = "canvas:bg";

export function mountBackground(el, vm, { gl, glNow }) {
  let installed = "";
  return view(el, vm, (bg, m) => {
    const { background, source } = m.shown.value;
    bg.dataset["background"] = background;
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
