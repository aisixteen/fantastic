// The page's click conventions. Pure.

/** A FOCUS click: ⌘-click on macOS, Ctrl-click elsewhere (Ctrl-click is the Mac's right click). */
export function isFocusClick(e, mac) {
  return mac ? e.metaKey : e.ctrlKey;
}

/** This tab runs on macOS. */
export function onMac() {
  const p = globalThis.navigator?.platform ?? "";
  return /Mac|iPhone|iPad/.test(p);
}
