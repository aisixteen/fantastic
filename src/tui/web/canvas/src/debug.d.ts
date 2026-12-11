// The pack's debug flag: `scripts/pack.sh` defines it for esbuild (`--define:FANTASTIC_DEBUG=…`),
// true in a debug pack (PACK_PROFILE=debug) and false in a release pack. It gates the debug page
// hook (#922, `bundles/canvas/page_hook.ts`); the minified release drops every branch it guards.
declare const FANTASTIC_DEBUG: boolean;
