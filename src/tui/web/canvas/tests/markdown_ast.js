// THE SHAPE OF A PARSED MARKDOWN TEXT, for the units: a node without where it was read from
// (`src`, `at`), so a test names what a node is and another one its source.

export function bare(x) {
  if (Array.isArray(x)) return x.map(bare);
  if (x === null || typeof x !== "object") return x;
  return Object.fromEntries(Object.entries(x).filter(([k]) => k !== "src" && k !== "at").map(([k, v]) => [k, bare(v)]));
}
