// The page's click conventions. Pure.

/** A FOCUS click: ⌘-click on macOS, Ctrl-click elsewhere (Ctrl-click is the Mac's right click). */
export function isFocusClick(e: { metaKey: boolean; ctrlKey: boolean }, mac: boolean): boolean {
  return mac ? e.metaKey : e.ctrlKey;
}

/** This tab runs on macOS. */
export function onMac(): boolean {
  const p = (globalThis.navigator as { platform?: string } | undefined)?.platform ?? "";
  return /Mac|iPhone|iPad/.test(p);
}
