# `images_other_wires` (E356): an image in a chat, on the Ollama and Responses wires

Free: no model. The scripted Ollama and Responses servers (`e2e/src/mocks/ollama.rs`,
`e2e/src/mocks/responses.rs`) record every request; the kernel's `ollama_backend` and
`responses_backend` providers run on the packaged host, every call over `web_rest`. It is
the same check as `images_openai_wire` (E295) on the two other forms.

Each chat reads `red.png` through its file bridge and sends it with a question. Then, for
each provider:

- the provider's `capabilities` setting says that the model takes images: Ollama gets the
  file's bytes in the user message's `images` and the question in its `content`; the
  Responses server gets an `input_image` part with a `data:` URL of the file's bytes, and
  the question in an `input_text` part after it;
- the setting says no, or names no entry for the model: the server gets the question with
  the image's alt text, and no image.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id images_other_wires --lanes 999
```
