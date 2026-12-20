// THE PAGE'S DEBUG FLAG (#922): true on a debug build's page, where the canvas installs the debug
// page hook (`bundles/canvas/page_hook.js`). The page crate serves this module as it is in a
// release build, and in a debug build serves it with the flag true (its build script); a
// release page does not hold the hook's module at all.
export const FANTASTIC_DEBUG = false;
