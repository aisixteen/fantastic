// A VENDORED STYLESHEET INSIDE A SHADOW ROOT: `index.html` links it in <head> (`data-fantastic-vendor`),
// and the page's CSS stops at a shadow root, so what is drawn in one takes the rules as text. The
// page's scripts run after the sheet has loaded. Its `@font-face` rules stay behind: a font is
// known to the whole document once the document has it, and its address is relative to the sheet.

export function vendorCss(name) {
  if (typeof document === "undefined") return "";
  const sheet = document.querySelector(`link[data-fantastic-vendor="${name}"]`)?.sheet;
  if (!sheet) return "";
  return [...sheet.cssRules].map((r) => r.cssText).filter((t) => !t.startsWith("@font-face")).join("\n");
}
