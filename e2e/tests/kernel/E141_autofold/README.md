# `autofold` (E141) — a large reply is folded, with its summary, from its first send; thoughts are markers; a recall stays whole (#556, #868); a malformed answer is re-asked and kept as sent (#766)

Free: no model. A scripted OpenAI-compatible server (the thought channel as in E119)
plays the model for one AI agent on the PACKAGED host of `RUNTIME`: an
`ai_chat.tools` chat naming a `vllm_backend` provider,
next to a `file_bridge` agent holding an 80 kB file. `context_window` is 262144, so a
page of that size is delivered inline.

The machine (#868): no byte of a sent request changes. A reply over 64,000 bytes is folded,
with its summary, in the first request that carries it; the store keeps it whole; a `recall`
brings it back as a new row, whole, never refolded.

- P1: the AI reads the big file. Request 2 carries the read reply folded, with its
  summary, and no body; the store holds it whole.
- P2: the next send shows the read reply as its tag line and the default type's
  `<folded id="B" verb="read" from="files" tokens="…"/> unfold: {…recall…}` marker with
  its summary on the next line (a fold carries its summary, so no head preview), and the two thoughts as
  `<thought id="N" tokens="…"/>` markers at the top of the next user-side messages (no
  assistant message holds one); none of their text. The AI then `recall`s row B by id:
  the reply holds the whole body.
- P2b (map-once, the free twin of E168 `unfold`): that marker is the type's template
  (`res/texts/marker_folded_reply_kept.txt`) filled with the stored row's facts, byte for
  byte, its unfold call `recall` with row B's id.
- P3: after the next answer the recall reply is never refolded: the recalled body is still
  whole in the request, and the store row B is still whole.
- P4: a malformed answer after thinking (a call in a foreign form (its call tag) and 50 closers)
  is re-asked inside its pass (#766): request 2 is request 1's messages unchanged, then
  the attempt as written, without its thought, and the `[malformed call — nothing ran]`
  report. The store keeps the attempt and its report.
- P5: the next request holds what the failed attempt said, not its call, its report or its thought.

```sh
# from the repo root
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id autofold --lanes 2
```
