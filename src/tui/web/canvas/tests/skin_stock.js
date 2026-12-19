import { STOCK_SKINS } from "../src/bundles/skin/stock.js";
import { SkinVM } from "../src/bundles/skin/skin_vm.js";
import { fakeKernel } from "./testkit.js";

// THE SKIN AGENT'S STOCK, FOR THE UNITS (#845): the stock skins (the page's `skin/stock/*.js`,
// which the skin agent's reflect carries), and a skin view-model that has taken that reflect.

export { STOCK_SKINS };

export const stockSkin = (name) => STOCK_SKINS.find((s) => s.name === name);

/** A skin view-model over a fake kernel that has taken the skin agent's reflect (`skin`: the record's pick). */
export function skinShown({ backdrop = "web", stock = STOCK_SKINS, skin = null, kernel = fakeKernel() } = {}) {
  const vm = new SkinVM({ kernel, id: "skin", backdrop });
  const why = vm.took({ skin, stock });
  if (why !== null) throw new Error(`[skin] ${why}`);
  return vm;
}
