//! connectors/mail — a mailbox as an agent, end to end. NO MODEL.
//!
//! Why whole product: the packaged host's `mail` agent speaks IMAP and SMTP to a server over
//! real sockets, its login comes from the credential store's variables, and the approval of a
//! mail comes from outside the kernel.
//!
//! A stand-in mail server (`mocks/mail.rs`) and the kernel's own `mail` agent on the PACKAGED
//! host, every call but the person's answer through `web_rest`; `helper` (a `user_probe` with a line on `mail`) is
//! the agent that asks for the sends:
//!
//!   1. READING: `list` shows the messages, `fetch` one with its text and its file; a mailbox
//!      outside the record's `mailboxes` is refused;
//!   2. A SEND WAITS: its question shows the recipients, the subject and the text, the call
//!      is still running, nobody has connected to the SMTP side; the asking agent's own yes is
//!      refused and the question stays open; a recipient outside `send_allow` is refused
//!      with no question;
//!   3. THE PERSON'S NO, given on the mail page (the page's own socket): `{sent: false}`, and the server never gets the mail;
//!   4. THE PERSON'S YES: the server gets that one mail, as it was shown;
//!   5. THE PASSWORD: in no reply (a refused login that repeats it too), not in the ledger, in
//!      no file of the state folder after the stop.

use fantastic_e2e::browser::canvas::page_call;
use fantastic_e2e::fixtures::passes::Watch;
use fantastic_e2e::fixtures::{get, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, Call, HostKernel};
use fantastic_e2e::lines;
use fantastic_e2e::mocks::mail::{MailServer, Msg};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{b64_encode, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "mail",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const USER_VAR: &str = "E2E_MAIL_USER";
const PASS_VAR: &str = "E2E_MAIL_PASSWORD";
const ME: &str = "me@corp.test";
const ANN: &str = "ann@corp.test";
/// The agent that asks for the mails; it holds a line on `mail`.
const HELPER: &str = "helper";
const FILE: &[u8] = b"rows,1,2,3";
/// The failure guard of one wait.
const BOUND: Duration = Duration::from_secs(30);

// ─── the run ──────────────────────────────────────────────────────────

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let pass = format!("mail-e2e-{}", token_hex(12));
    // the kernel's STORE reads the login (env backend), never a record
    spec.env.push((USER_VAR.to_string(), ME.to_string()));
    spec.env.push((PASS_VAR.to_string(), pass.clone()));
    let inbox = vec![
        Msg::text(1, ANN, ME, "Lunch", "Shall we meet at noon?"),
        Msg::with_file(
            2,
            "bo@corp.test",
            ME,
            "Numbers",
            "The table is attached.",
            ("table.csv", FILE),
        ),
    ];
    let server = MailServer::start(ME, &pass, vec![("INBOX", inbox), ("Private", vec![])]).await?;
    let work = oslayer::mkdtemp("e2e-mail-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut run = Run {
        server: &server,
        pass: &pass,
        replies: Vec::new(),
    };
    let out = run.steps(&mut hk, &work, &mut c).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// A send that waits for the person.
struct Waiting {
    /// The call of [`HELPER`] that asked for it: it settles once the mail's send does.
    call: Value,
    /// The question, as `inquiries` lists it.
    question: Value,
}

struct Run<'a> {
    server: &'a MailServer,
    pass: &'a str,
    /// Every reply this test got, for the password check.
    replies: Vec<String>,
}

impl Run<'_> {
    /// `payload` to `target` as the person's client; the reply is kept.
    async fn ask(&mut self, hk: &HostKernel, target: &str, payload: Value) -> Result<Value> {
        let r = hk.send(target, payload).await?.data;
        self.replies.push(r.to_string());
        Ok(r)
    }

    /// `payload` to `mail` as [`HELPER`]; the onward result.
    async fn as_helper(&mut self, hk: &HostKernel, payload: Value) -> Result<Value> {
        let r = self
            .ask(
                hk,
                HELPER,
                json!({"type": "send", "target": "mail", "payload": payload}),
            )
            .await?;
        Ok(if r.get("sent").is_some() {
            r["result"].clone()
        } else {
            json!({"error": format!("{HELPER} did not relay: {}", short(&r, 200))})
        })
    }

    async fn questions(&mut self, hk: &HostKernel) -> Result<Vec<Value>> {
        let r = self.ask(hk, "mail", json!({"type": "inquiries"})).await?;
        Ok(r["inquiries"].as_array().cloned().unwrap_or_default())
    }

    /// [`HELPER`] asks for a mail to [`ANN`]; returned once its question is open.
    async fn asks_to_send(
        &mut self,
        hk: &HostKernel,
        seen: &Watch,
        subject: &str,
        text: &str,
    ) -> Result<Waiting> {
        // live before the call, so its settle is not missed
        hk.settles().await?;
        let before = seen.of("inquiry_opened").len();
        let mail = json!({"type": "send", "to": [ANN], "subject": subject, "text": text});
        let ack = hk
            .post(
                HELPER,
                json!({"type": "send", "target": "mail", "payload": mail}),
                &Call::default(),
            )
            .await?;
        let opened =
            |evs: &[Value]| evs.iter().filter(|e| e["type"] == "inquiry_opened").count() > before;
        if !seen.wait_all(opened, BOUND.as_secs_f64()).await {
            return Err(format!("{subject}: no question opened: {}", short(&ack, 200)).into());
        }
        let question = self.questions(hk).await?.pop().unwrap_or(Value::Null);
        Ok(Waiting {
            call: ack["pid"].clone(),
            question,
        })
    }

    /// The person answers the question of `w` on the mail page: the call the page of `mail`
    /// makes, over its own socket. What [`HELPER`]'s send came to. An answer that is not taken
    /// fails here, and the send is cancelled: it would wait for ever.
    async fn person(
        &mut self,
        hk: &HostKernel,
        c: &mut Checks,
        w: &Waiting,
        yes: bool,
    ) -> Result<Value> {
        let re = &w.question["re"];
        let said = if yes { "yes" } else { "no" };
        let answer = json!({"type": "answer_inquiry", "re": re, "answer": yes});
        let r = page_call(hk.port, "mail", "mail", answer, BOUND.as_secs_f64()).await?;
        self.replies.push(r.to_string());
        if !c.need(
            r["answered"] == *re,
            format!("the person's {said} is taken: {}", short(&r, 200)),
        ) {
            let r = hk
                .send("kernel", json!({"type": "cancel", "task_id": re}))
                .await?;
            println!("  the unanswered send is cancelled: {}", short(&r, 200));
            return Ok(json!({"error": format!("the person's {said} was not taken")}));
        }
        let settled = hk.settles().await?.wait(&w.call, BOUND).await?.data;
        self.replies.push(settled.to_string());
        Ok(settled["result"].clone())
    }

    async fn steps(&mut self, hk: &mut HostKernel, work: &Path, c: &mut Checks) -> Result<()> {
        self.set_up(hk, c).await?;
        self.reading(hk, c).await?;
        self.sending(hk, c).await?;
        self.password(hk, work, c).await
    }

    async fn set_up(&mut self, hk: &HostKernel, c: &mut Checks) -> Result<()> {
        let root = hk.root_id.clone();
        // one ref for both servers, bound to their host
        let refs = json!({"mail": {"host": "127.0.0.1", "env": {"username": USER_VAR, "password": PASS_VAR}}});
        let r = self
            .ask(
                hk,
                &root,
                json!({"type": "update_agent", "id": "creds", "refs": refs}),
            )
            .await?;
        c.need(
            r["updated"] == true,
            format!("the mail login is declared on creds: {}", short(&r, 200)),
        );
        let at = |port: u16| json!({"host": "127.0.0.1", "port": port, "tls": false});
        let rec = hk
            .create(
                json!({"parent_id": "rest", "handler_module": "mail.tools", "id": "mail",
                           "imap": at(self.server.imap_port), "smtp": at(self.server.smtp_port),
                           "credentials": {"store": "creds", "ref": "mail"},
                           "mailboxes": ["INBOX"], "send_allow": [ANN],
                           "can": {"creds": get()}}),
            )
            .await?;
        self.replies.push(rec.data.to_string());
        c.need(
            rec["id"] == "mail",
            format!("create mail: {}", short(&rec, 200)),
        );
        let line = lines::call(&["list", "send", "inquiries", "answer_inquiry"]);
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": HELPER, "can": {"mail": line}}))
            .await?;
        c.need(
            rec["id"] == HELPER,
            format!("create {HELPER}: {}", short(&rec, 200)),
        );
        Ok(())
    }

    // 1 · reading
    async fn reading(&mut self, hk: &HostKernel, c: &mut Checks) -> Result<()> {
        let r = self
            .ask(hk, "mail", json!({"type": "list", "mailbox": "INBOX"}))
            .await?;
        let rows: Vec<(Value, Value)> = r["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| (m["uid"].clone(), m["subject"].clone()))
            .collect();
        c.need(
            rows == [(json!(1), json!("Lunch")), (json!(2), json!("Numbers"))],
            format!("list shows both messages: {}", short(&r, 300)),
        );
        let r = self
            .ask(
                hk,
                "mail",
                json!({"type": "fetch", "mailbox": "INBOX", "uid": 1}),
            )
            .await?;
        let from = r["from"].to_string();
        c.need(
            r["text"]
                .as_str()
                .is_some_and(|t| t.trim() == "Shall we meet at noon?")
                && from.contains(ANN),
            format!(
                "fetch gives the message's text and its sender: {}",
                short(&r, 300)
            ),
        );
        let r = self
            .ask(
                hk,
                "mail",
                json!({"type": "fetch", "mailbox": "INBOX", "uid": 2, "attachment": "table.csv"}),
            )
            .await?;
        c.need(
            r["attachments"][0]["name"] == "table.csv"
                && r["attachment"]["base64"] == b64_encode(FILE),
            format!(
                "fetch gives the attached file's own bytes: {}",
                short(&r, 300)
            ),
        );
        let r = self
            .ask(hk, "mail", json!({"type": "list", "mailbox": "Private"}))
            .await?;
        c.need(
            r["reason"] == "not_allowed",
            format!(
                "a mailbox outside the record is refused: {}",
                short(&r, 200)
            ),
        );
        c.need(
            !self.server.commands().iter().any(|l| l.contains("Private")),
            "and the server is never asked for it",
        );
        Ok(())
    }

    // 2, 3, 4 · sending
    async fn sending(&mut self, hk: &HostKernel, c: &mut Checks) -> Result<()> {
        let seen = Watch::start(hk.port, "mail").await?;
        let w = self
            .asks_to_send(hk, &seen, "Not today", "I stay at my desk.")
            .await?;
        let text = w.question["text"].as_str().unwrap_or("").to_string();
        c.need(
            [ANN, "Not today", "I stay at my desk."]
                .iter()
                .all(|part| text.contains(part)),
            format!("the question shows the recipient, the subject and the text: {text:?}"),
        );
        c.need(
            w.question["asker"] == HELPER,
            format!("and who asks: {}", w.question["asker"]),
        );

        // the agent that asked cannot say yes for the person
        let re = w.question["re"].clone();
        let got = self
            .as_helper(
                hk,
                json!({"type": "answer_inquiry", "re": re, "answer": true}),
            )
            .await?;
        c.need(
            got["reason"] == "not_allowed" && got["arg"] == "re",
            format!(
                "the asking agent's own yes is refused: {}",
                short(&got, 200)
            ),
        );
        // a recipient that is not on the list never becomes a question
        let mail =
            json!({"type": "send", "to": [ANN, "eve@other.test"], "subject": "Out", "text": "x"});
        let got = self.as_helper(hk, mail).await?;
        c.need(
            got["reason"] == "not_allowed" && got["arg"] == "to",
            format!(
                "a recipient outside `send_allow` is refused: {}",
                short(&got, 200)
            ),
        );

        // read after both refusals: a send that did not wait would have reached the server
        let open: Vec<Value> = self
            .questions(hk)
            .await?
            .iter()
            .map(|q| q["re"].clone())
            .collect();
        c.need(
            open == [re.clone()],
            format!("only the first question is open, still: {open:?}"),
        );
        let ps = self.ask(hk, "kernel", json!({"type": "ps"})).await?;
        let running = ps["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|t| t["id"] == re);
        c.need(
            running,
            format!(
                "the send is still running, waiting for the answer: {}",
                short(&ps, 300)
            ),
        );
        c.need(
            self.server.smtp_sessions() == 0,
            format!(
                "nobody has connected to the SMTP side: {} sessions",
                self.server.smtp_sessions()
            ),
        );

        // the person says no
        let r = self.person(hk, c, &w, false).await?;
        c.need(
            r == json!({"sent": false}),
            format!(
                "on no the send answers that nothing was sent: {}",
                short(&r, 200)
            ),
        );
        c.need(
            self.server.smtp_sessions() == 0,
            "and still nobody has connected to the SMTP side",
        );

        // the person says yes
        let w = self
            .asks_to_send(hk, &seen, "See you", "Noon is fine.")
            .await?;
        let r = self.person(hk, c, &w, true).await?;
        c.need(
            r["sent"] == true,
            format!(
                "on yes the send answers that the mail is sent: {}",
                short(&r, 200)
            ),
        );
        let sent = self.server.sent();
        let whole = sent.first().is_some_and(|m| {
            m.from == ME
                && m.rcpt == [ANN]
                && m.data.contains("Subject: See you\r\n")
                && m.data.contains("Noon is fine.")
        });
        c.need(
            whole,
            format!("the server got the approved mail as it was shown: {sent:?}"),
        );
        Ok(())
    }

    // 5 · the password
    async fn password(&mut self, hk: &mut HostKernel, work: &Path, c: &mut Checks) -> Result<()> {
        // a server that repeats the login it refuses: the agent does not pass it on
        self.server.refuse_logins(true);
        let r = self
            .ask(hk, "mail", json!({"type": "list", "mailbox": "INBOX"}))
            .await?;
        c.need(
            r["reason"] == "unauthorized",
            format!(
                "a refused login is said: {}",
                short(&r, 200).replace(self.pass, "<password>")
            ),
        );
        self.ask(hk, "mail", json!({"type": "reflect"})).await?;
        self.ask(hk, "kernel", json!({"type": "ledger"})).await?;
        let shown = self
            .replies
            .iter()
            .filter(|r| r.contains(self.pass))
            .count();
        c.need(
            shown == 0,
            format!(
                "the password is in none of {} replies, the ledger among them ({shown})",
                self.replies.len()
            ),
        );

        let code = hk.stop().await?;
        println!("  kernel stopped (exit {code})");
        // read once the kernel is gone: nothing can still be on its way
        let sent = self.server.sent();
        c.need(
            sent.iter().all(|m| m.data.contains("Subject: See you\r\n")) && sent.len() <= 1,
            format!(
                "no other mail ever reached the server: {} mails",
                sent.len()
            ),
        );
        let files: Vec<_> = oslayer::walk(&work.join(".fantastic"))
            .into_iter()
            .filter(|f| f.is_file())
            .collect();
        let key = self.pass.as_bytes();
        let held: Vec<String> = files
            .iter()
            .filter(|f| std::fs::read(f).map_or(true, |b| b.windows(key.len()).any(|w| w == key)))
            .map(|f| f.strip_prefix(work).unwrap_or(f).display().to_string())
            .collect();
        c.need(
            !files.is_empty() && held.is_empty(),
            format!("the password is in no file of the state folder (an unreadable file counts as holding it) ({} files): {held:?}", files.len()),
        );
        Ok(())
    }
}
