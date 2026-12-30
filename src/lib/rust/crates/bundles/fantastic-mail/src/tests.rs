//! The mail agent against in-process fake IMAP and SMTP servers, through a real
//! credential store (file backend under a temp dir): list, fetch, mark, the mailbox
//! and recipient allowlists, the approval of every send, and the login never shown.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fantastic_credential_store::test_support as creds;
use fantastic_kernel::{Agent, AgentId, Item, Kernel, Outcome, Status};
use serde_json::{json, Map, Value};

use crate::test_servers::{self as fake, ImapState, Msg, SmtpState};
use crate::{MailBundle, HANDLER_MODULE};

struct Rig {
    kernel: Arc<Kernel>,
    imap: Arc<Mutex<ImapState>>,
    smtp: Arc<Mutex<SmtpState>>,
    _tmp: tempfile::TempDir,
}

fn msg(uid: u32, flags: &[&str], raw: Vec<u8>) -> Msg {
    Msg {
        uid,
        flags: flags.iter().map(|f| (*f).to_string()).collect(),
        raw,
    }
}

async fn rig() -> Rig {
    rig_with(fake::PASS, |_| {}).await
}

/// A rig whose stored password is `password` and whose record `tweak` may change.
async fn rig_with(password: &str, tweak: impl FnOnce(&mut Map<String, Value>)) -> Rig {
    rig_on(password, tweak, None).await
}

/// A rig whose credential store holds every call of the mail agent until its gate
/// opens (a slow store, #795).
async fn rig_held() -> (Rig, creds::Gate) {
    let (store, gate) = creds::held_bundle("mail");
    (rig_on(fake::PASS, |_| {}, Some(store)).await, gate)
}

/// [`rig_with`] on `held` as the credential store, else the plain test store.
async fn rig_on(
    password: &str,
    tweak: impl FnOnce(&mut Map<String, Value>),
    held: Option<creds::HeldBundle>,
) -> Rig {
    let imap = Arc::new(Mutex::new(ImapState::default()));
    {
        let mut st = imap.lock().unwrap();
        st.boxes.insert(
            "INBOX".into(),
            vec![
                msg(
                    1,
                    &["\\Seen"],
                    fake::message("ann@example.org", "Hello", "m1@x", "first body"),
                ),
                msg(
                    2,
                    &[],
                    fake::message("bob@example.org", "Lunch?", "m2@x", "noon at the usual"),
                ),
                msg(
                    3,
                    &[],
                    fake::with_attachment("cy@example.org", "Plan", "m3@x"),
                ),
            ],
        );
        st.boxes.insert(
            "Archive".into(),
            vec![msg(
                7,
                &["\\Seen"],
                fake::message("old@example.org", "Old", "m7@x", "old"),
            )],
        );
        st.boxes.insert(
            "Secret".into(),
            vec![msg(
                9,
                &[],
                fake::message("x@example.org", "Hidden", "m9@x", "nope"),
            )],
        );
    }
    let smtp = Arc::new(Mutex::new(SmtpState::default()));
    let (iport, sport) = (
        fake::imap(Arc::clone(&imap)).await,
        fake::smtp(Arc::clone(&smtp)).await,
    );

    let tmp = tempfile::TempDir::new().unwrap();
    let mut kernel = Kernel::new();
    match held {
        Some(h) => kernel
            .bundles
            .register(fantastic_credential_store::HANDLER_MODULE, h),
        None => kernel
            .bundles
            .register(fantastic_credential_store::HANDLER_MODULE, creds::bundle()),
    }
    kernel
        .bundles
        .register(HANDLER_MODULE, MailBundle::default());
    kernel.bundles.register(WIRE, Wire);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        json!({"guid": "g1"}).as_object().cloned().unwrap(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));

    // the login: a ref bound to the local host, holding username and password
    let store = creds::ensure_store(&kernel, tmp.path(), "mail").await;
    let declared = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": store.0, "refs": {"main": {"host": ["127.0.0.1", "localhost"]}}}),
        )])
        .await
        .remove(0)
        .result;
    assert_eq!(declared["updated"], json!(true), "{declared}");
    let set = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(store, json!({"type": "set", "ref": "main", "fields": {"username": fake::USER, "password": password}}))])
        .await
        .remove(0)
        .result;
    assert_eq!(set["stored"], json!(true), "{set}");

    let mut meta = Map::new();
    meta.insert(
        "imap".into(),
        json!({"host": "127.0.0.1", "port": iport, "tls": false}),
    );
    // one ref serves both servers: the SMTP one is named by another host
    meta.insert(
        "smtp".into(),
        json!({"host": "localhost", "port": sport, "tls": false}),
    );
    meta.insert("mailboxes".into(), json!(["INBOX", "Archive"]));
    meta.insert(
        "send_allow".into(),
        json!(["friend@example.org", "corp.test"]),
    );
    creds::add_credentials(&mut meta, "main");
    tweak(&mut meta);
    fantastic_kernel::test_support::register(
        &kernel,
        Agent::new(
            AgentId::from("mail"),
            Some(HANDLER_MODULE.to_string()),
            Some(root.id.clone()),
            meta,
            PathBuf::new(),
            false,
        ),
    );
    Rig {
        kernel,
        imap,
        smtp,
        _tmp: tmp,
    }
}

async fn send(k: &Arc<Kernel>, payload: Value) -> Outcome {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from("mail"), payload)])
        .await
        .remove(0)
}

fn reason(o: &Outcome) -> String {
    o.result["reason"].as_str().unwrap_or("").to_string()
}

fn no_secret(v: &Value) {
    let text = v.to_string();
    assert!(!text.contains(fake::PASS), "the password is in {text}");
    assert!(
        !text.contains("invalid login"),
        "a server's words are repeated in {text}"
    );
}

/// Wait for the inquiry `send` raised, check the SMTP server was not touched, answer it:
/// the question the person saw, and what they were answered.
async fn approve(r: &Rig, answer: Value) -> (String, Outcome) {
    for _ in 0..500 {
        let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
        if let Some(first) = q["inquiries"].get(0) {
            let text = first["text"].as_str().unwrap().to_string();
            assert_eq!(first["kind"], json!("confirm"));
            assert!(
                r.smtp.lock().unwrap().mails.is_empty(),
                "sent before the answer"
            );
            let out = send(
                &r.kernel,
                json!({"type": "answer_inquiry", "re": first["re"], "answer": answer}),
            )
            .await;
            return (text, out);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no inquiry was raised");
}

#[tokio::test]
async fn list_fetch_and_mark() {
    let r = rig().await;
    let all = send(&r.kernel, json!({"type": "list", "mailbox": "INBOX"})).await;
    assert_eq!(all.status, Status::Completed, "{}", all.result);
    let msgs = all.result["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[1]["uid"], json!(2));
    assert_eq!(msgs[1]["from"], json!(["bob@example.org"]));
    assert_eq!(msgs[1]["to"], json!(["me@corp.test"]));
    assert_eq!(msgs[1]["subject"], json!("Lunch?"));
    assert_eq!(msgs[1]["flags"], json!([]));
    assert_eq!(msgs[0]["flags"], json!(["\\Seen"]));
    assert!(msgs[1]["date"]
        .as_str()
        .unwrap()
        .starts_with("2026-11-16T10:00:00"));

    let unseen = send(
        &r.kernel,
        json!({"type": "list", "mailbox": "INBOX", "unseen": true}),
    )
    .await;
    assert_eq!(unseen.result["messages"].as_array().unwrap().len(), 2);
    let limited = send(
        &r.kernel,
        json!({"type": "list", "mailbox": "INBOX", "limit": 1}),
    )
    .await;
    assert_eq!(limited.result["messages"][0]["uid"], json!(3), "the newest");
    // the day goes to the server in the protocol's own form
    let since = send(
        &r.kernel,
        json!({"type": "list", "mailbox": "INBOX", "since": "2026-03-05"}),
    )
    .await;
    assert_eq!(since.status, Status::Completed, "{}", since.result);
    let asked = r.imap.lock().unwrap().commands.clone();
    assert!(
        asked
            .iter()
            .any(|c| c.contains("SEARCH") && c.contains("SINCE 5-Mar-2026")),
        "{asked:?}"
    );

    let f = send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 3}),
    )
    .await
    .result;
    assert_eq!(f["subject"], json!("Plan"));
    assert_eq!(f["text"].as_str().unwrap().trim(), "see attached");
    assert_eq!(f["attachments"], json!([{"name": "plan.pdf", "size": 8}]));
    let missing = send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 99}),
    )
    .await;
    assert_eq!(reason(&missing), "not_found", "{}", missing.result);

    let m = send(
        &r.kernel,
        json!({"type": "mark", "mailbox": "INBOX", "uid": 2, "seen": true, "flag": true}),
    )
    .await;
    assert_eq!(m.status, Status::Completed, "{}", m.result);
    let flags = m.result["flags"].as_array().unwrap().clone();
    assert!(
        flags.contains(&json!("\\Seen")) && flags.contains(&json!("\\Flagged")),
        "{flags:?}"
    );
    let unseen = send(
        &r.kernel,
        json!({"type": "list", "mailbox": "INBOX", "unseen": true}),
    )
    .await;
    assert_eq!(unseen.result["messages"].as_array().unwrap().len(), 1);
    let back = send(
        &r.kernel,
        json!({"type": "mark", "mailbox": "INBOX", "uid": 2, "seen": false}),
    )
    .await;
    assert!(!back.result["flags"]
        .as_array()
        .unwrap()
        .contains(&json!("\\Seen")));
    let none = send(
        &r.kernel,
        json!({"type": "mark", "mailbox": "INBOX", "uid": 2}),
    )
    .await;
    assert_eq!(reason(&none), "missing_arg", "{}", none.result);
    // fetch reads without marking seen
    send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 2}),
    )
    .await;
    let st = r.imap.lock().unwrap();
    assert!(!st.boxes["INBOX"][1].flags.contains(&"\\Seen".to_string()));
}

#[tokio::test]
async fn a_mailbox_outside_the_list_is_refused() {
    let r = rig().await;
    for verb in [
        json!({"type": "list", "mailbox": "Secret"}),
        json!({"type": "fetch", "mailbox": "Secret", "uid": 9}),
        json!({"type": "mark", "mailbox": "Secret", "uid": 9, "seen": true}),
    ] {
        let o = send(&r.kernel, verb).await;
        assert_eq!(reason(&o), "not_allowed", "{}", o.result);
    }
    assert!(
        r.imap.lock().unwrap().commands.is_empty(),
        "the server was not even asked"
    );
    // an agent with no list allows nothing
    let r = rig_with(fake::PASS, |m| {
        m.remove("mailboxes");
    })
    .await;
    assert_eq!(
        reason(&send(&r.kernel, json!({"type": "list", "mailbox": "INBOX"})).await),
        "not_allowed"
    );
}

#[tokio::test]
async fn send_waits_for_the_inquiry_and_sends_on_yes() {
    let r = rig().await;
    let payload = json!({"type": "send", "to": ["friend@example.org", "Pat@Corp.Test"], "subject": "Re: Lunch?", "text": "Noon works.\nSee you.", "reply_to_uid": 2});
    let (out, (asked, _)) = tokio::join!(send(&r.kernel, payload), approve(&r, json!(true)));
    assert_eq!(out.status, Status::Completed, "{}", out.result);
    assert_eq!(out.result["sent"], json!(true));
    let id = out.result["message_id"].as_str().unwrap().to_string();
    // the person saw recipients, subject and text
    assert!(
        asked.contains("friend@example.org") && asked.contains("Pat@Corp.Test"),
        "{asked}"
    );
    assert!(
        asked.contains("Re: Lunch?") && asked.contains("Noon works."),
        "{asked}"
    );
    {
        let st = r.smtp.lock().unwrap();
        assert_eq!(st.mails.len(), 1);
        let m = &st.mails[0];
        assert_eq!(m.from, fake::USER);
        assert_eq!(m.rcpt, vec!["friend@example.org", "Pat@Corp.Test"]);
        assert!(
            m.data.contains("Subject: Re: Lunch?") && m.data.contains("Noon works."),
            "{}",
            m.data
        );
        assert!(
            m.data.contains(&format!("Message-ID: <{id}>")),
            "{}",
            m.data
        );
        assert!(m.data.contains("In-Reply-To: <m2@x>"), "{}", m.data);
    }
    // the answered question is closed, and the send is on the record's recent list
    let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
    assert_eq!(q["inquiries"], json!([]));
    let refl = send(&r.kernel, json!({"type": "reflect"})).await.result;
    assert_eq!(refl["recent_sends"][0]["subject"], json!("Re: Lunch?"));
    assert_eq!(refl["recent_sends"][0]["approved_by"], json!("operator"));
    no_secret(&refl);
}

#[tokio::test]
async fn send_sends_nothing_on_no() {
    let r = rig().await;
    let payload =
        json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
    let (out, _) = tokio::join!(send(&r.kernel, payload), approve(&r, json!(false)));
    assert_eq!(out.status, Status::Completed, "{}", out.result);
    assert_eq!(out.result, json!({"sent": false}));
    assert!(r.smtp.lock().unwrap().mails.is_empty());
    let refl = send(&r.kernel, json!({"type": "reflect"})).await.result;
    assert_eq!(refl["recent_sends"], json!([]));
    // words other than yes are no, too
    let payload =
        json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
    let (out, _) = tokio::join!(send(&r.kernel, payload), approve(&r, json!("maybe later")));
    assert_eq!(out.result, json!({"sent": false}));
    assert!(r.smtp.lock().unwrap().mails.is_empty());
}

#[tokio::test]
async fn send_refuses_a_recipient_outside_send_allow_without_asking() {
    let r = rig().await;
    for to in [
        json!(["friend@example.org", "stranger@evil.test"]),
        json!(["x@sub.corp.test"]),
        json!(["other@example.org"]),
    ] {
        let o = send(
            &r.kernel,
            json!({"type": "send", "to": to, "subject": "s", "text": "t"}),
        )
        .await;
        assert_eq!(reason(&o), "not_allowed", "{}", o.result);
    }
    let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
    assert_eq!(q["inquiries"], json!([]), "no one was asked");
    assert!(r.smtp.lock().unwrap().mails.is_empty());
    // a malformed address never reaches the agent
    let o = send(
        &r.kernel,
        json!({"type": "send", "to": ["not an address"], "subject": "s", "text": "t"}),
    )
    .await;
    assert_eq!(reason(&o), "bad_arg", "{}", o.result);
    // no list allows nobody
    let r = rig_with(fake::PASS, |m| {
        m.remove("send_allow");
    })
    .await;
    let o = send(
        &r.kernel,
        json!({"type": "send", "to": ["friend@example.org"], "subject": "s", "text": "t"}),
    )
    .await;
    assert_eq!(reason(&o), "not_allowed");
}

#[tokio::test]
async fn the_login_is_never_echoed() {
    // a wrong password: the servers repeat it, the agent does not
    let r = rig_with("wrong-pass-5521", |_| {}).await;
    let o = send(&r.kernel, json!({"type": "list", "mailbox": "INBOX"})).await;
    assert_eq!(reason(&o), "unauthorized", "{}", o.result);
    assert!(
        !o.result.to_string().contains("wrong-pass-5521"),
        "{}",
        o.result
    );
    assert!(
        !o.result.to_string().contains("invalid login"),
        "{}",
        o.result
    );
    let payload =
        json!({"type": "send", "to": ["friend@example.org"], "subject": "s", "text": "t"});
    let (o, _) = tokio::join!(send(&r.kernel, payload), approve(&r, json!(true)));
    assert_eq!(reason(&o), "unauthorized", "{}", o.result);
    assert!(
        !o.result.to_string().contains("wrong-pass-5521"),
        "{}",
        o.result
    );
    assert!(
        !o.result.to_string().contains("bad credentials"),
        "{}",
        o.result
    );
    assert_eq!(r.smtp.lock().unwrap().auth_failures, 1);
    // and a good one appears in no reply
    let r = rig().await;
    for v in [
        send(&r.kernel, json!({"type": "list", "mailbox": "INBOX"}))
            .await
            .result,
        send(
            &r.kernel,
            json!({"type": "fetch", "mailbox": "INBOX", "uid": 1}),
        )
        .await
        .result,
        send(&r.kernel, json!({"type": "reflect"})).await.result,
    ] {
        no_secret(&v);
    }
}

#[tokio::test]
async fn reflect_says_how_it_is_set_up() {
    let r = rig().await;
    let v = send(&r.kernel, json!({"type": "reflect"})).await.result;
    assert_eq!(v["account"], json!(fake::USER));
    assert_eq!(v["login"], json!("password"));
    assert_eq!(v["mailboxes"], json!(["INBOX", "Archive"]));
    assert_eq!(v["send_allow"], json!(["friend@example.org", "corp.test"]));
}

#[tokio::test]
async fn reflect_has_no_view() {
    let r = rig().await;
    let v = send(&r.kernel, json!({"type": "reflect"})).await.result;
    assert!(v.get("view").is_none(), "{v}");
}

#[test]
fn renderer_is_declared() {
    use fantastic_kernel::bundle::Handler;
    let src = Handler::renderer(&MailBundle::default(), &Map::new()).expect("a renderer");
    assert!(src.contains("export function mount(ctx)"), "{src}");
    assert!(src.contains("agent.call("), "it calls its own verbs: {src}");
    assert!(
        src.contains("agent.reflect()"),
        "its reflect is the plain one: {src}"
    );
    assert!(!src.contains("type: \"reflect\""), "{src}");
}

#[tokio::test]
async fn only_a_person_approves_a_send() {
    use fantastic_kernel::test_support::as_agent;
    // each caller holds its own line on `mail`; the mail agent keeps no list
    let r = rig_with(fake::PASS, |_| {}).await;
    let root = r.kernel.root().unwrap().id.clone();
    for name in ["asker", "other"] {
        fantastic_kernel::test_support::register(
            &r.kernel,
            Agent::new(
                AgentId::from(name),
                None,
                Some(root.clone()),
                json!({"can": {"mail": {"call": ["*"]}}})
                    .as_object()
                    .cloned()
                    .unwrap(),
                PathBuf::new(),
                false,
            ),
        );
    }
    let payload =
        json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
    let asker_send = as_agent(AgentId::from("asker"), send(&r.kernel, payload));
    let answers = async {
        let mut re = Value::Null;
        for _ in 0..500 {
            let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
            if let Some(first) = q["inquiries"].get(0) {
                re = first["re"].clone();
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!re.is_null(), "no inquiry was raised");
        // the asker and another agent answering yes: refused, nothing sent, still open
        for who in ["asker", "other"] {
            let o = as_agent(
                AgentId::from(who),
                send(
                    &r.kernel,
                    json!({"type": "answer_inquiry", "re": re, "answer": true}),
                ),
            )
            .await;
            assert_eq!(reason(&o), "not_allowed", "{who}: {}", o.result);
        }
        assert!(r.smtp.lock().unwrap().mails.is_empty());
        let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
        assert_eq!(
            q["inquiries"].as_array().unwrap().len(),
            1,
            "the question stays open"
        );
        // a person's no ends it
        send(
            &r.kernel,
            json!({"type": "answer_inquiry", "re": re, "answer": false}),
        )
        .await;
    };
    let (out, ()) = tokio::join!(asker_send, answers);
    assert_eq!(out.result, json!({"sent": false}), "{}", out.result);
    assert!(r.smtp.lock().unwrap().mails.is_empty());
}

#[tokio::test]
async fn fetch_returns_one_attachment_when_asked_and_refuses_one_over_the_cap() {
    use base64::Engine;
    let r = rig().await;
    let o = send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 3, "attachment": "plan.pdf"}),
    )
    .await
    .result;
    assert_eq!(o["attachment"]["name"], json!("plan.pdf"), "{o}");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(o["attachment"]["base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(bytes, b"ABCDEFGH");
    assert_eq!(o["attachment"]["size"], json!(8));
    // without the argument no bytes come
    let o = send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 3}),
    )
    .await
    .result;
    assert!(o.get("attachment").is_none(), "{o}");
    let o = send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 3, "attachment": "nope.pdf"}),
    )
    .await;
    assert_eq!(reason(&o), "not_found", "{}", o.result);
    // over the cap (1 MiB)
    let big = base64::engine::general_purpose::STANDARD.encode(vec![b'z'; 1024 * 1024 + 1]);
    let raw = format!(
        "From: a@example.org\r\nTo: me@corp.test\r\nSubject: Big\r\nMessage-ID: <big@x>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=XX\r\n\r\n--XX\r\nContent-Type: text/plain\r\n\r\nbig\r\n--XX\r\nContent-Type: application/octet-stream; name=\"big.bin\"\r\nContent-Disposition: attachment; filename=\"big.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{big}\r\n--XX--\r\n"
    );
    r.imap
        .lock()
        .unwrap()
        .boxes
        .get_mut("INBOX")
        .unwrap()
        .push(msg(4, &[], raw.into_bytes()));
    let o = send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 4, "attachment": "big.bin"}),
    )
    .await;
    assert_eq!(reason(&o), "limit", "{}", o.result);
    assert!(!o.result.to_string().contains("eno="), "{}", o.result);
    // the listing of names and sizes still works for it
    let o = send(
        &r.kernel,
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 4}),
    )
    .await
    .result;
    assert_eq!(o["attachments"][0]["size"], json!(1024 * 1024 + 1), "{o}");
}

#[tokio::test]
async fn tls_false_is_for_a_loopback_host_only() {
    for field in ["imap", "smtp"] {
        let r = rig_with(fake::PASS, |m| {
            m.insert(
                field.into(),
                json!({"host": "mail.example.com", "port": 143, "tls": false}),
            );
        })
        .await;
        let hit = if field == "imap" {
            send(&r.kernel, json!({"type": "list", "mailbox": "INBOX"})).await
        } else {
            send(
                &r.kernel,
                json!({"type": "send", "to": ["friend@example.org"], "subject": "s", "text": "t"}),
            )
            .await
        };
        let hit = &hit;
        assert_eq!(reason(hit), "bad_arg", "{field}: {}", hit.result);
        assert_eq!(hit.result["arg"], json!(field));
        no_secret(&hit.result);
    }
    // loopback spellings pass the check (the connection itself is not attempted for ::1 here)
    for h in ["127.0.0.1", "localhost", "LOCALHOST", "::1", "[::1]"] {
        let m = json!({"imap": {"host": h, "port": 143, "tls": false}})
            .as_object()
            .cloned()
            .unwrap();
        assert!(
            super::endpoint(&m, "imap", &AgentId::from("mail")).is_ok(),
            "{h}"
        );
    }
}

/// WHAT CHANGED, PUBLISHED: a mark is `marked {mailbox, uid}` and a sent mail is
/// `sent {message_id, to}` on the agent's own inbox, so a renderer listening re-reads on
/// those only; a refused mark and a send answered no publish nothing.
#[tokio::test]
async fn a_mark_and_a_sent_mail_are_published_on_the_agents_inbox() {
    let r = rig().await;
    let mut rx = r.kernel.ensure_inbox(&AgentId::from("mail_view"));
    assert!(fantastic_kernel::send::as_operator(
        r.kernel
            .watch(&AgentId::from("mail"), AgentId::from("mail_view"))
    )
    .await
    .is_none());
    send(
        &r.kernel,
        json!({"type": "mark", "mailbox": "INBOX", "uid": 2, "seen": true}),
    )
    .await;
    send(
        &r.kernel,
        json!({"type": "mark", "mailbox": "INBOX", "uid": 2}),
    )
    .await;
    let no = json!({"type": "send", "to": ["friend@example.org"], "subject": "No", "text": "x"});
    let _ = tokio::join!(send(&r.kernel, no), approve(&r, json!(false)));
    let yes = json!({"type": "send", "to": ["friend@example.org"], "subject": "Yes", "text": "x"});
    let (out, _) = tokio::join!(send(&r.kernel, yes), approve(&r, json!(true)));
    let mut got = Vec::new();
    while let Ok(Some(it)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
        if matches!(it.payload["type"].as_str(), Some("marked" | "sent")) {
            got.push(Value::clone(&it.payload));
        }
    }
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(
        got[0],
        json!({"type": "marked", "mailbox": "INBOX", "uid": 2})
    );
    assert_eq!(got[1]["type"], json!("sent"));
    assert_eq!(got[1]["message_id"], out.result["message_id"]);
    assert_eq!(got[1]["to"], json!(["friend@example.org"]));
}

/// THE APPROVAL IS A MESSAGE (#795): a `send` defers its settle and its handler
/// returns; nothing waits on the person. A `send` whose call ended first (its
/// deadline) sends nothing when the person answers yes later.
#[tokio::test]
async fn a_send_whose_call_ended_sends_nothing_on_a_later_yes() {
    let r = rig().await;
    let payload =
        json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
    let out = fantastic_kernel::test_support::send_settled(
        &r.kernel,
        vec![Item::new(AgentId::from("mail"), payload).with_timeout(0.3)],
    )
    .await
    .remove(0);
    assert_eq!(out.status, Status::TimedOut, "{}", out.result);
    // its question went with it
    let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
    assert_eq!(q["inquiries"], json!([]));
    let re = out.pid.expect("a pid").0;
    let late = send(
        &r.kernel,
        json!({"type": "answer_inquiry", "re": re, "answer": true}),
    )
    .await;
    assert_eq!(reason(&late), "not_found", "{}", late.result);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        r.smtp.lock().unwrap().mails.is_empty(),
        "a cancelled send was sent"
    );
}

/// THE PERSON IS TOLD WHAT HAPPENED TO THE MAIL (#1329): the question names the agent
/// that asked, its answer is answered with the send's own outcome, and its closing is
/// published. A question whose send is gone (a restart) says so, and closes too.
#[tokio::test]
async fn the_answer_to_an_approval_says_what_happened_to_the_mail() {
    use fantastic_kernel::test_support::as_agent;
    // a question a restart left on the record, with no send behind it
    let r = rig_with(fake::PASS, |m| {
        m.insert(
            "open_inquiries".into(),
            json!([{"re": 999_999, "asker": "asker", "text": "Send this mail?", "kind": "confirm",
                    "options": null, "request_id": null, "reply_client_id": "mail", "ts": 1.0}]),
        );
    })
    .await;
    let lost = send(
        &r.kernel,
        json!({"type": "answer_inquiry", "re": 999_999, "answer": true}),
    )
    .await;
    assert_eq!(reason(&lost), "not_found", "{}", lost.result);
    assert!(
        lost.result["error"]
            .as_str()
            .unwrap()
            .contains("nothing was sent"),
        "{}",
        lost.result
    );
    let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
    assert_eq!(q["inquiries"], json!([]), "the lost question is closed");

    let root = r.kernel.root().unwrap().id.clone();
    fantastic_kernel::test_support::register(
        &r.kernel,
        Agent::new(
            AgentId::from("asker"),
            None,
            Some(root),
            json!({"can": {"mail": {"call": ["*"]}}})
                .as_object()
                .cloned()
                .unwrap(),
            PathBuf::new(),
            false,
        ),
    );
    let mut rx = r.kernel.ensure_inbox(&AgentId::from("mail_view"));
    assert!(fantastic_kernel::send::as_operator(
        r.kernel
            .watch(&AgentId::from("mail"), AgentId::from("mail_view"))
    )
    .await
    .is_none());
    for (yes, sent) in [(true, true), (false, false)] {
        let payload =
            json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
        let asked = as_agent(AgentId::from("asker"), send(&r.kernel, payload));
        let (out, (_, told)) = tokio::join!(asked, async {
            let told = approve(&r, json!(yes)).await;
            r.smtp.lock().unwrap().mails.clear();
            told
        });
        assert_eq!(told.status, Status::Completed, "{}", told.result);
        assert_eq!(told.result["asker"], json!("asker"), "{}", told.result);
        assert_eq!(told.result["sent"], json!(sent), "{}", told.result);
        assert_eq!(told.result["message_id"], out.result["message_id"]);
        let re = told.result["answered"].clone();
        loop {
            let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .expect("the question's closing was never published")
                .expect("inbox open")
                .payload;
            if ev["type"] == "inquiry_closed" && ev["re"] == re {
                assert_eq!(ev["asker"], json!("asker"));
                break;
            }
        }
    }
}

/// THE LOGIN READ IS A STEP (#795): a `list` defers and sends the login read to the
/// credential store; while the store holds it the call stays open and the IMAP server
/// is not reached; the read's settle signs in and settles the call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_login_read_is_a_step_and_its_settle_signs_in() {
    let (r, gate) = rig_held().await;
    let k = Arc::clone(&r.kernel);
    let list =
        tokio::spawn(async move { send(&k, json!({"type": "list", "mailbox": "INBOX"})).await });
    for _ in 0..250 {
        if gate.held() >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gate.held() >= 1, "the login was never read");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !list.is_finished(),
        "list was answered before its login was read"
    );
    gate.open();
    let out = tokio::time::timeout(Duration::from_secs(5), list)
        .await
        .expect("list never settled")
        .unwrap();
    assert_eq!(out.status, Status::Completed, "{}", out.result);
    assert_eq!(
        out.result["messages"].as_array().map(Vec::len),
        Some(3),
        "{}",
        out.result
    );
}

/// Every argument, given as text, is read as the type it is declared; a wrong one is
/// refused by its path.
#[test]
fn every_declared_argument_reads_from_text_and_refuses_by_its_path() {
    use fantastic_kernel::test_support::arguments::{unread, unrefused};
    let wrong = [
        unread(&crate::MailBundle::default()),
        unrefused(&crate::MailBundle::default()),
    ]
    .concat();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a caller and the approving person read when a mail verb cannot be done.
#[path = "tests_errors.rs"]
mod errors;

/// The bundle of [`Wire`].
const WIRE: &str = "wire.tools";

fantastic_kernel::stand_in_verbs!(wire_verbs {
    Carry "carry" { payload: serde_json::Value },
});

/// A stand-in for a page's wire leg (this crate does not depend on the web): `carry`
/// sends its `payload` to `mail` as itself and settles with what mail answered.
struct Wire;

#[async_trait::async_trait]
impl fantastic_kernel::Handler for Wire {
    type Call = wire_verbs::Call;
    fn name(&self) -> &str {
        "wire"
    }
    fn man(&self) -> &'static str {
        "A test stand-in for a wire leg."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        wire_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        let wire_verbs::Call::Carry(a) = call else {
            return Ok(Some(json!({"sentence": "wire"})));
        };
        let pid = match kernel.defer() {
            Ok(d) => d.pid(),
            Err(refused) => return Ok(Some(refused)),
        };
        let k = Arc::clone(kernel);
        kernel
            .call_then(
                Item::new(AgentId::from("mail"), a.payload),
                move |out| async move {
                    k.settle_deferred(pid, Outcome::new(Some(pid), out.status, out.result));
                },
            )
            .await;
        Ok(None)
    }
}

/// A rig with the wire stand-in `wire` and the agent `driver`: `wire` holds a line on
/// `mail`, `driver` one on `wire`.
async fn rig_wired() -> Rig {
    let r = rig().await;
    let root = r.kernel.root().unwrap().id.clone();
    for (name, module, can) in [
        ("wire", Some(WIRE), json!({"mail": {"call": ["*"]}})),
        ("driver", None, json!({"wire": {"call": ["*"]}})),
    ] {
        fantastic_kernel::test_support::register(
            &r.kernel,
            Agent::new(
                AgentId::from(name),
                module.map(str::to_string),
                Some(root.clone()),
                json!({"can": can}).as_object().cloned().unwrap(),
                PathBuf::new(),
                false,
            ),
        );
    }
    r
}

/// `payload` sent to mail through `wire`, noted as made on the page of `page` (`None`:
/// a frame the transport does not note); what mail answered.
async fn over_wire(k: &Arc<Kernel>, page: Option<&str>, payload: Value) -> Outcome {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let launch = k.call(
        Item::new(
            AgentId::from("wire"),
            json!({"type": "carry", "payload": payload}),
        ),
        move |out| async move {
            let _ = tx.send(out);
        },
    );
    let ack = fantastic_kernel::send::as_operator(async {
        match page {
            Some(p) => fantastic_kernel::inquiry::from_page(k, &AgentId::from(p), launch).await,
            None => launch.await,
        }
    })
    .await;
    assert_eq!(ack.status, Status::Accepted, "{}", ack.result);
    rx.await.expect("the wire's call settles")
}

/// The `re` of the one send that waits for the person.
async fn waiting(k: &Arc<Kernel>) -> Value {
    for _ in 0..500 {
        let q = send(k, json!({"type": "inquiries"})).await.result;
        if let Some(first) = q["inquiries"].get(0) {
            return first["re"].clone();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no inquiry was raised");
}

/// A yes given on the mail agent's own page sends the mail, and the sent mail says where
/// it was approved.
#[tokio::test]
async fn a_yes_on_the_mail_page_sends_the_mail() {
    let r = rig_wired().await;
    let mail = json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
    let (out, told) = tokio::join!(send(&r.kernel, mail), async {
        let re = waiting(&r.kernel).await;
        let yes = json!({"type": "answer_inquiry", "re": re, "answer": true});
        over_wire(&r.kernel, Some("mail"), yes).await
    });
    assert_eq!(out.result["sent"], json!(true), "{}", out.result);
    assert_eq!(told.result["sent"], json!(true), "{}", told.result);
    assert_eq!(r.smtp.lock().unwrap().mails.len(), 1);
    let refl = send(&r.kernel, json!({"type": "reflect"})).await.result;
    assert_eq!(refl["recent_sends"][0]["approved_by"], json!("mail page"));
}

/// The same leg carries others' answers, and none of them is the person's: another agent's
/// page, a frame that is on no page, and an agent that drives the leg itself. Each is
/// refused, nothing is sent and the question stays open; the mail page's no then ends it.
#[tokio::test]
async fn an_answer_over_the_same_leg_from_anywhere_else_is_refused() {
    let r = rig_wired().await;
    let mail = json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
    let (out, ()) = tokio::join!(send(&r.kernel, mail), async {
        let re = waiting(&r.kernel).await;
        let answer = |yes: bool| json!({"type": "answer_inquiry", "re": re, "answer": yes});
        let driven = fantastic_kernel::test_support::as_agent(
            AgentId::from("driver"),
            fantastic_kernel::test_support::settled(
                &r.kernel,
                vec![Item::new(
                    AgentId::from("wire"),
                    json!({"type": "carry", "payload": answer(true)}),
                )],
            ),
        )
        .await
        .remove(0);
        for (who, o) in [
            (
                "another agent's page",
                over_wire(&r.kernel, Some("driver"), answer(true)).await,
            ),
            ("no page", over_wire(&r.kernel, None, answer(true)).await),
            ("an agent driving the leg", driven),
        ] {
            assert_eq!(reason(&o), "not_allowed", "{who}: {}", o.result);
        }
        assert_eq!(waiting(&r.kernel).await, re, "the question stays open");
        let no = over_wire(&r.kernel, Some("mail"), answer(false)).await;
        assert_eq!(no.result["sent"], json!(false), "{}", no.result);
    });
    assert_eq!(out.result, json!({"sent": false}), "{}", out.result);
    assert!(r.smtp.lock().unwrap().mails.is_empty());
}
