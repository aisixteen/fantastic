# `mail` (E355): a mailbox as an agent

Free: no model. A stand-in mail server (`e2e/src/mocks/mail.rs`: IMAP and SMTP on
loopback, one login for both) and the kernel's `mail` agent on the packaged host, every
call but the person's answer over `web_rest`. A second agent, `helper`, holds a line on `mail` and asks for the
sends.

What it checks:

- `list` shows the mailbox's messages, `fetch` the text of one and the bytes of its
  attached file; a mailbox that is not in the record is refused;
- a `send` holds a question with the recipients, the subject and the text, and waits:
  until the answer the call is still running and nobody has connected to the SMTP side;
- the agent that asked for the mail cannot approve it: refused, the question stays open;
- a recipient outside `send_allow` is refused with no question;
- the person says no: the send answers `{sent: false}` and the server never gets the mail;
- the person says yes: the server gets that one mail, as it was shown;
- the password is in no reply (also when the server repeats it in a refused login), not in
  the ledger, and in no file of the state folder after the kernel stops.

The person answers on the mail page: the probe makes the page's own call, over the page's own
socket (`/mail/ws`). Owner's decision, 2026-12-28.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --id mail --lanes 999
```
