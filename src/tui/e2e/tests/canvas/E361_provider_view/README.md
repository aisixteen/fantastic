# E361 `provider_view` — the view of a model provider

Every `*_backend` bundle ships the same view. Three providers are placed on the shipped canvas page, and none is asked for an answer: `server`, an `openai_backend` that is configured and names a key; `engine`, a `stdio_backend` with a command alone; `plain`, a `vllm_backend` with an endpoint and no model. A real Chrome opens the page (1400 x 900); each cell is 300 px wide, then `server` and `engine` are 900.

Small cells:

1. `server`: the endpoint, the models, the key's store and ref and the settings are what its `reflect` answers; it says "Configured";
2. `engine`: it says "Not configured" and names its tokenizer and its model as missing; no row speaks of a key;
3. `plain`: it is configured without a model, which its server names.

Then, without a reload:

4. another model, endpoint and temperature in the record of `server` show;
5. `engine` gets its tokenizer and its model: it says "Configured", and nothing is missing.

6. Large cells: the same values, with nothing scrolled sideways (checked in the small cells too).

7. The view has no control: nothing in it takes a click or the focus.

8. No error on the page.

Pictures (`provider-<small|large>-<dark|day>.png` of `server`, `unconfigured-<small|large>-<dark|day>.png` of `engine` before it is configured) are written beside the run's other files.
