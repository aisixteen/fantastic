// THE DEMO'S CONTENT MODEL — sections of scenes of steps, all DATA.
//
// A SECTION is a topic ("the kernel and its agents"); it plays one or more
// SCENES. A scene is one schematic diagram — nodes and edges, each with a
// position for a WIDE stage (desktop, landscape) and a TALL one (phones) — and
// a list of STEPS. A step is one beat of the story: a caption, the parts it
// reveals, the parts it puts in focus, and the messages it shows travelling
// along edges. Adding, removing or reordering sections is editing data
// (`sections/index.js`); nothing in the player knows a section by name.

/** The two stages, in viewBox units. Every position is authored against one. */
export const STAGE = {
  wide: { w: 1000, h: 560 },
  tall: { w: 560, h: 760 },
};

/** Default box size per kind. */
export function boxOf(n) {
  const base = n.kind === "kernel" ? { w: 200, h: 72 } : n.kind === "human" ? { w: 120, h: 56 } : { w: 168, h: 64 };
  return { w: n.w ?? base.w, h: n.h ?? base.h };
}
