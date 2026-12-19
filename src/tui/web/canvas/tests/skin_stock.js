import day from "../../../bundles/fantastic-skin/src/res/stock/day.tokens.json" with { type: "json" };
import dark from "../../../bundles/fantastic-skin/src/res/stock/dark.tokens.json" with { type: "json" };
import glass from "../../../bundles/fantastic-skin/src/res/stock/glass.tokens.json" with { type: "json" };
import { SkinVM } from "../src/bundles/skin/skin_vm.js";
import { fakeKernel } from "./testkit.js";

// THE SKIN AGENT'S STOCK, FOR THE UNITS (#845): the stock skins are the skin agent's resources
// (`fantastic-skin/src/res/stock`), read here from the crate as its reflect gives them, and a
// skin view-model that has taken that reflect.

export const STOCK_SKINS = [
  { name: "day", tokens: day },
  { name: "dark", tokens: dark },
  { name: "glass", tokens: glass },
];

export const stockSkin = (name) => STOCK_SKINS.find((s) => s.name === name);

/** A skin view-model over a fake kernel that has taken the skin agent's reflect (`skin`: the record's pick). */
export function skinShown({ backdrop = "web", stock = STOCK_SKINS, skin = null, kernel = fakeKernel() } = {}) {
  const vm = new SkinVM({ kernel, backdrop });
  const why = vm.took({ skin, stock });
  if (why !== null) throw new Error(`[skin] ${why}`);
  return vm;
}
