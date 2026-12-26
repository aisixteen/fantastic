import katex from "katex";

// ONE FORMULA, drawn by the vendored KaTeX as nodes of its own (HTML for the eye, MathML for a
// screen reader). It fetches nothing and runs nothing: `trust: false` refuses links, pictures and
// attributes a formula asks for. A formula KaTeX cannot read is not drawn at all.

const OPTIONS = { throwOnError: true, trust: false, strict: "ignore", maxSize: 50 };

/** Draw the formula `tex` into `into`; null, or why it cannot be drawn. */
export function drawMath(tex, display, into) {
  try {
    katex.render(tex, into, { ...OPTIONS, displayMode: display });
    return null;
  } catch (e) {
    // a mistake in the formula (`ParseError`), or one nested so deep that no stack holds it
    return e instanceof Error ? e.message : String(e);
  }
}
