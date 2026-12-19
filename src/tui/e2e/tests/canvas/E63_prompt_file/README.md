# E63 · prompt_file — the project's system block

Scripted (`costs: free`): the model is the parity chat stub, which records each
request's system message and answers plain text.

**PASS** when every check holds:

| check | what |
|---|---|
| seeded | a fresh project's `<state>/prompt.md` is `{self}\n\n{howto}` |
| pass1 · pass1_default | the first pass's system block is the default one (its id, the how-tos), placeholders filled |
| ai_names_file | the canvas AI (seeded as its records: the chat and its provider) names `file_bridge_id: prompt_file` and `system_prompt_file: prompt.md` |
| records_persist | the kernel's records never persist through the prompt bridge (its root is its own folder, not the project) |
| pass2 · pass2_edited | after an edit of the file, the next pass's block is the edit — its own id still filled, the replaced default gone — with no restart |
