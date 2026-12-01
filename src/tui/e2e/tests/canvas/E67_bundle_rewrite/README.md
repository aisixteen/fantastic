# E67 bundle_rewrite

The owner's tip-3 run, scripted (no model): a python agent placed from the
popup, its bundle rewritten in ONE save (agent.py + bundle.yaml + renderer.js),
its frame redrawn with the new renderer (a click reaches the agent through its
`web_call`), the folder copied to a new name and placed again from the popup's
`host · bundles`.

    cargo run --manifest-path e2e/Cargo.toml --locked -- probe src/tui/e2e/tests/canvas/E67_bundle_rewrite
