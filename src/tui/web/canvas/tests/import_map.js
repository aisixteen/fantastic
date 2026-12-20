// THE PAGE'S IMPORT MAP, FOR NODE: the page's modules (and the agents' renderers) import the
// vendored libraries and the base client by bare name (`@preact/signals-core`, `three`,
// `@fantastic/client/vm.js`), which the browser resolves
// through the import map of `index.html`. Node reads the same map (`src/import_map.json`) here,
// so a unit imports a module exactly as the page loads it.
//
//   node --import ./tests/import_map.js --test "tests/**/*.test.js"
import { registerHooks } from "node:module";
import { readFileSync } from "node:fs";

const SRC = new URL("../src/", import.meta.url);
const { imports } = JSON.parse(readFileSync(new URL("import_map.json", SRC), "utf8"));
// a file the binary serves from another crate (`fantastic-canvas-page`'s `FILE_HEAD`): node
// reads it where it is written
const SERVED = {
  "./shared/file_head.mjs": new URL("../../../../lib/rust/crates/bundles/fantastic-file/src/file_head.mjs", import.meta.url).href,
};

registerHooks({
  resolve(specifier, context, next) {
    if (Object.hasOwn(imports, specifier)) return next(SERVED[imports[specifier]] ?? new URL(imports[specifier], SRC).href, context);
    // a prefix entry (`"@fantastic/client/": "./client/"`) maps everything under it
    const prefix = Object.keys(imports).find((k) => k.endsWith("/") && specifier.startsWith(k));
    if (prefix !== undefined) return next(new URL(imports[prefix] + specifier.slice(prefix.length), SRC).href, context);
    return next(specifier, context);
  },
});
