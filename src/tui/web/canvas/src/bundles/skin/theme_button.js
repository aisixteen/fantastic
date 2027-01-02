import { iconSvg } from "../../client/face.js";
import { effect, untracked } from "../../client/vm.js";

// THE DAY AND NIGHT SWITCH: one button that shows where a press leads (a moon by day, a sun by night) and turns the
// page's skin (`skin_vm.js`, `turn`). The pick is the skin agent's, so every page on this kernel turns with it. A
// refusal is said by `say`.

export function themeButton(skin, say) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "theme-switch";
  b.addEventListener("click", () => {
    void skin.turn().then((why) => why !== null && say(`✕ ${why}`));
  });
  effect(() => {
    const day = skin.colorScheme.value === "light";
    const label = day ? "Night theme" : "Day theme";
    untracked(() => {
      b.innerHTML = iconSvg(day ? "moon" : "sun");
      b.title = label;
      b.setAttribute("aria-label", label);
    });
  });
  return b;
}
