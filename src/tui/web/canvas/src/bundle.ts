// Rolled-up bundle entry — the esbuild entrypoint for the canvas page's zip (see
// ../scripts/pack.sh). The bundle has no HTML scaffold, so every vendor byte and
// the css live inside the single output file: `xterm.css` is inlined via esbuild's
// `text` loader and injected once (the terminal service copies it into each
// terminal's shadow root), then the page boots (`client/boot.ts`). esbuild's
// `--alias` maps the bare vendor specifiers (`three`, `@xterm/*`) to `vendor/*.js`.
//
// This file is EXCLUDED from the tsconfig (the css import is esbuild-only).
import xtermCss from "./vendor/xterm.css";

const style = document.createElement("style");
style.dataset.fantasticVendor = "xterm";
style.textContent = xtermCss;
document.head.appendChild(style);

// lazy, so the css <style> lands before the page mounts
await import("./client/boot.ts");
