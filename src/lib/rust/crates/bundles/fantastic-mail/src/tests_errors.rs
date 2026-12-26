//! What a caller and the person who approves read when a mail verb cannot be done: a
//! record that names no server, a login the store does not give, a message that is not
//! there, and an approval whose send fails after the yes.

use super::*;

/// Change the mail agent's record, as the operator's own edit of it would.
fn edit(r: &Rig, field: &str, value: Value) {
    let mut m = Map::new();
    m.insert(field.into(), value);
    fantastic_kernel::test_support::update(&r.kernel, &AgentId::from("mail"), m);
}

fn mail_to_friend(reply_to_uid: Option<u32>) -> Value {
    let mut p = json!({"type": "send", "to": ["friend@example.org"], "subject": "Hi", "text": "x"});
    if let Some(uid) = reply_to_uid {
        p["reply_to_uid"] = json!(uid);
    }
    p
}

/// A record whose server is not named, or is named wrong, is refused by the field, and a
/// send so is refused before a person is asked.
#[tokio::test]
async fn a_server_missing_or_malformed_on_the_record_is_refused_by_its_field() {
    let list = json!({"type": "list", "mailbox": "INBOX"});
    for (field, call) in [("imap", list), ("smtp", mail_to_friend(None))] {
        let r = rig().await;
        edit(&r, field, Value::Null);
        let o = send(&r.kernel, call.clone()).await;
        assert_eq!(o.status, Status::Errored);
        assert_eq!(reason(&o), "missing_arg", "{}", o.result);
        assert_eq!(o.result["arg"], json!(field));
        assert_eq!(
            o.result["error"],
            json!(format!(
                "mail: no `{field}` on the record — name the server (host, port, tls)"
            ))
        );
        // a record edited by hand: the write itself would be refused
        edit(&r, field, json!({"host": "127.0.0.1", "port": "imaps"}));
        let o = send(&r.kernel, call).await;
        assert_eq!(reason(&o), "bad_arg", "{}", o.result);
        assert_eq!(o.result["arg"], json!(field));
        let error = o.result["error"].as_str().unwrap();
        let want = format!("mail: the record's `{field}` is malformed: ");
        assert!(error.starts_with(&want), "{error}");
        let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
        assert_eq!(q["inquiries"], json!([]), "no one was asked");
        assert!(r.imap.lock().unwrap().commands.is_empty());
    }
}

/// A login the store does not give is `unauthorized`, naming the store and the ref: no
/// server is reached, and no person is asked to approve a mail that cannot go.
#[tokio::test]
async fn a_login_that_cannot_be_read_reaches_no_server_and_asks_no_one() {
    let r = rig().await;
    let meta = r.kernel.resolve_target("mail").unwrap().record().meta;
    let store = meta["credentials"]["store"].clone();
    edit(&r, "credentials", json!({"store": store, "ref": "other"}));
    for call in [
        json!({"type": "list", "mailbox": "INBOX"}),
        json!({"type": "fetch", "mailbox": "INBOX", "uid": 1}),
        json!({"type": "mark", "mailbox": "INBOX", "uid": 1, "seen": true}),
        mail_to_friend(None),
    ] {
        let o = send(&r.kernel, call.clone()).await;
        assert_eq!(o.status, Status::Errored, "{call}");
        assert_eq!(reason(&o), "unauthorized", "{call}: {}", o.result);
        let error = o.result["error"].as_str().unwrap();
        assert!(error.contains("/other"), "{call}: {error}");
    }
    let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
    assert_eq!(q["inquiries"], json!([]), "no one was asked");
    assert!(r.imap.lock().unwrap().commands.is_empty());
    assert_eq!(r.smtp.lock().unwrap().auth_failures, 0);
    // the agent still says how it is set up, with no account
    let v = send(&r.kernel, json!({"type": "reflect"})).await.result;
    assert_eq!(v["account"], Value::Null, "{v}");
    assert_eq!(v["mailboxes"], json!(["INBOX", "Archive"]), "{v}");
}

/// A message past the size cap is refused by its size alone: its body is never asked for.
#[tokio::test]
async fn a_message_past_the_cap_is_not_fetched() {
    let r = rig().await;
    let cap = crate::imap::MAX_MESSAGE;
    let raw = |len: usize| {
        let mut m = fake::message("a@example.org", "Big", "big@x", "");
        m.resize(len, b'z');
        m
    };
    {
        let mut st = r.imap.lock().unwrap();
        let inbox = st.boxes.get_mut("INBOX").unwrap();
        inbox.push(msg(4, &[], raw(cap)));
        inbox.push(msg(5, &[], raw(cap + 1)));
    }
    let fetch = |uid: u32| json!({"type": "fetch", "mailbox": "INBOX", "uid": uid});
    let o = send(&r.kernel, fetch(5)).await;
    assert_eq!(reason(&o), "limit", "{}", o.result);
    assert_eq!(
        o.result["error"],
        json!(format!(
            "mail: message 5 is larger than {cap} bytes — not fetched"
        ))
    );
    assert!(
        !r.imap
            .lock()
            .unwrap()
            .commands
            .iter()
            .any(|c| c.contains("BODY")),
        "its body was asked for"
    );
    let o = send(&r.kernel, fetch(4)).await;
    assert_eq!(o.status, Status::Completed, "at the cap it is fetched");
}

/// A message that goes between its size and its body, and one that holds nothing, are
/// told apart: the first is not there, the second cannot be read.
#[tokio::test]
async fn a_message_gone_mid_fetch_or_empty_is_no_message() {
    let r = rig().await;
    {
        let mut st = r.imap.lock().unwrap();
        st.expunged_after_size = Some(2);
        st.boxes
            .get_mut("INBOX")
            .unwrap()
            .push(msg(4, &[], Vec::new()));
    }
    for (uid, reason_, error) in [
        (2, "not_found", "mail: no message 2 in INBOX"),
        (4, "transport_error", "mail: message 4 could not be read"),
    ] {
        let o = send(
            &r.kernel,
            json!({"type": "fetch", "mailbox": "INBOX", "uid": uid}),
        )
        .await;
        assert_eq!(o.status, Status::Errored);
        assert_eq!(reason(&o), reason_, "{}", o.result);
        assert_eq!(o.result["error"], json!(error));
    }
}

/// A mark of a message that is not there is refused and publishes nothing.
#[tokio::test]
async fn a_mark_of_no_message_is_refused_and_publishes_nothing() {
    let r = rig().await;
    let mut rx = r.kernel.ensure_inbox(&AgentId::from("mail"));
    let o = send(
        &r.kernel,
        json!({"type": "mark", "mailbox": "INBOX", "uid": 99, "seen": true}),
    )
    .await;
    assert_eq!(reason(&o), "not_found", "{}", o.result);
    assert_eq!(o.result["error"], json!("mail: no message 99 in INBOX"));
    while let Some(item) = rx.try_recv() {
        assert_ne!(item.payload["type"], "marked", "{}", item.payload);
    }
}

/// THE YES CAME, THE MAIL CANNOT GO: whatever is missing by then ends the send with why,
/// told to the caller and to the person alike; nothing is sent, nothing is recorded as
/// sent and the question is closed.
#[tokio::test]
async fn an_approved_send_that_cannot_go_tells_both_why_and_sends_nothing() {
    type Break = fn(&Rig);
    let no_ref: Break = |r| edit(r, "credentials", json!({"store": "nowhere", "ref": "main"}));
    let cases: [(&str, Option<u32>, Break, &str, &str); 7] = [
        (
            "the SMTP server is gone from the record",
            None,
            |r| edit(r, "smtp", Value::Null),
            "missing_arg",
            "mail: no `smtp` on the record",
        ),
        (
            "the login is gone",
            None,
            no_ref,
            "unauthorized",
            "mail: credentials nowhere/main",
        ),
        (
            "a reply with no mailbox to thread it by",
            Some(2),
            |r| edit(r, "mailboxes", json!([])),
            "not_allowed",
            "mail: reply_to_uid needs a mailbox in `mailboxes`",
        ),
        (
            "a reply with no IMAP server",
            Some(2),
            |r| edit(r, "imap", Value::Null),
            "missing_arg",
            "mail: no `imap` on the record",
        ),
        (
            "a login that is not for the IMAP host",
            Some(2),
            |r| {
                edit(
                    r,
                    "imap",
                    json!({"host": "imap.elsewhere.test", "port": 993}),
                )
            },
            "unauthorized",
            "mail: credentials ",
        ),
        (
            "a reply to no message",
            Some(99),
            |_| {},
            "not_found",
            "mail: no message 99 in INBOX to reply to",
        ),
        (
            "a mailbox the server does not have",
            Some(2),
            |r| edit(r, "mailboxes", json!(["Gone"])),
            "transport_error",
            "mail: IMAP select on 127.0.0.1: ",
        ),
    ];
    for (what, reply_to, break_it, why, error) in cases {
        let r = rig().await;
        let answered = async {
            let re = question(&r).await;
            break_it(&r);
            let yes = json!({"type": "answer_inquiry", "re": re, "answer": true});
            send(&r.kernel, yes).await
        };
        let (out, told) = tokio::join!(send(&r.kernel, mail_to_friend(reply_to)), answered);
        for (who, o) in [("the caller", &out), ("the person", &told)] {
            assert_eq!(o.status, Status::Errored, "{what}, {who}");
            assert_eq!(reason(o), why, "{what}, {who}: {}", o.result);
            let got = o.result["error"].as_str().unwrap();
            assert!(got.starts_with(error), "{what}, {who}: {got}");
            assert!(o.result.get("answered").is_none(), "{what}: {}", o.result);
            no_secret(&o.result);
        }
        assert!(r.smtp.lock().unwrap().mails.is_empty(), "{what}");
        let refl = send(&r.kernel, json!({"type": "reflect"})).await.result;
        assert_eq!(refl["recent_sends"], json!([]), "{what}");
        assert_eq!(refl["open"], json!(0), "{what}: the question stays");
    }
}

/// The open question's id, once a `send` raised it.
async fn question(r: &Rig) -> Value {
    let mut rx = r.kernel.ensure_inbox(&AgentId::from("mail"));
    loop {
        let q = send(&r.kernel, json!({"type": "inquiries"})).await.result;
        if let Some(first) = q["inquiries"].get(0) {
            return first["re"].clone();
        }
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("no inquiry was raised")
            .expect("inbox open");
    }
}
