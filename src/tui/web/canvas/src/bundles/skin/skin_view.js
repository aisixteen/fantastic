import { view } from "../../client/vm.js";

// THE SKIN'S VIEW: the page's ONE <style id="fantastic-skin"> (first in <head>: every view's own
// <style> comes after it and reads its variables) and `<html data-skin data-backdrop>`, kept to
// the skin view-model. The unmount.

const STYLE_ID = "fantastic-skin";

export function mountSkin(doc, vm) {
  return view(doc, vm, (d, m) => {
    let style = d.getElementById(STYLE_ID);
    if (style === null) {
      style = d.createElement("style");
      style.id = STYLE_ID;
      d.head.prepend(style);
    }
    const text = m.text.value;
    if (style.textContent !== text) style.textContent = text;
    d.documentElement.dataset["skin"] = m.name.value;
    d.documentElement.dataset["backdrop"] = m.backdrop.value;
    d.documentElement.style.colorScheme = m.colorScheme.value;
  });
}
