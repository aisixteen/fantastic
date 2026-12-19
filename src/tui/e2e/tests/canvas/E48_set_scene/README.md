# E48 `set_scene`

Inferred from GL backgrounds and visual effects. Asked for the Moire scene in its Lagoon colours: the AI picks it by name on the background agent (#845), holding the one line `background: {update: [background]}`.

**PASS**: the background agent's record picks `moire-lagoon` (read with its `reflect`), the page logged no Syntax/Reference error, and the canvas agent is still `delete_lock: true`.
