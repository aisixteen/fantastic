# A corrected answer leaves the view (E347)

Free, Rust lane: no model, no fixture. One chat whose model has a call form of its own, one
sqlite store, a restart in the middle.

The model reads a file, answers one time in another form and is asked again, reads the file again,
writes a report with a call in that other form and is asked again; after the restart it reads once
more. Each right answer after a wrong one is text with no call. The probe
compares the requests the server received: the wrong call and the two notes are in their re-asks and
in no request after them, what the wrong answers said opens the answer that followed, and the request
after a correction is the one before the wrong answer plus the new messages.

Several wrong answers in one pass: `scripted_ai` (E119) and `foreign_cut_give_up` (E140), which also
stops a chat that never answers right. The unit twins are in
`fantastic-ai/src/tests_machine.rs` (`s5d` to `s5g`).

Run (when the owner runs e2e): `--no-model --id drop_corrected`.
