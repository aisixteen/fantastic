//! A STAND-IN MAIL SERVER on loopback: IMAP for reading and SMTP for sending, just enough of
//! each protocol for the kernel's `mail` agent, written as `fantastic-mail`'s own
//! `test_servers.rs` is for its units. Plain TCP, one login for both. It keeps what it was
//! asked and every mail it took, and a login it refuses is REPEATED in its answer, password
//! included, as some servers do: the agent must not pass that on.

use crate::Result;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One message of a mailbox.
#[derive(Clone, Debug)]
pub struct Msg {
    /// Its uid.
    pub uid: u32,
    /// Its flags, such as `\Seen`.
    pub flags: Vec<String>,
    /// The message as it came: headers, an empty line, the body, CRLF line ends.
    pub raw: Vec<u8>,
}

impl Msg {
    /// A plain text message to `to`, not seen yet.
    #[must_use]
    pub fn text(uid: u32, from: &str, to: &str, subject: &str, body: &str) -> Self {
        let raw = format!(
            "{}Content-Type: text/plain\r\n\r\n{body}\r\n",
            head(uid, from, to, subject)
        );
        Self {
            uid,
            flags: Vec::new(),
            raw: raw.into_bytes(),
        }
    }

    /// A message with the text `body` and one attached file.
    #[must_use]
    pub fn with_file(
        uid: u32,
        from: &str,
        to: &str,
        subject: &str,
        body: &str,
        file: (&str, &[u8]),
    ) -> Self {
        let (name, bytes) = file;
        let raw = format!(
            "{}Content-Type: multipart/mixed; boundary=XX\r\n\r\n--XX\r\nContent-Type: text/plain\r\n\r\n{body}\r\n--XX\r\nContent-Type: application/octet-stream; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--XX--\r\n",
            head(uid, from, to, subject),
            crate::value::b64_encode(bytes)
        );
        Self {
            uid,
            flags: Vec::new(),
            raw: raw.into_bytes(),
        }
    }
}

fn head(uid: u32, from: &str, to: &str, subject: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nDate: Mon, 16 Nov 2026 10:00:00 +0000\r\nMessage-ID: <{uid}@stand-in.test>\r\nMIME-Version: 1.0\r\n"
    )
}

/// A mail the SMTP side took.
#[derive(Clone, Debug, Default)]
pub struct Sent {
    /// The envelope's sender.
    pub from: String,
    /// The envelope's recipients.
    pub rcpt: Vec<String>,
    /// The message: headers and body.
    pub data: String,
}

#[derive(Default)]
struct State {
    boxes: BTreeMap<String, Vec<Msg>>,
    refuse: bool,
    commands: Vec<String>,
    smtp_sessions: usize,
    sent: Vec<Sent>,
}

struct Inner {
    user: String,
    pass: String,
    state: Mutex<State>,
}

impl Inner {
    fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("mail state")
    }

    fn takes(&self, user: &str, pass: &str) -> bool {
        user == self.user && pass == self.pass && !self.st().refuse
    }
}

/// The running pair; dropping it stops both.
pub struct MailServer {
    /// The port IMAP listens on.
    pub imap_port: u16,
    /// The port SMTP listens on.
    pub smtp_port: u16,
    inner: Arc<Inner>,
    tasks: [tokio::task::JoinHandle<()>; 2],
}

impl MailServer {
    /// Serve `boxes` (`(name, messages)`) to the login `user` / `pass`, on two free ports.
    ///
    /// # Errors
    /// A port that cannot be bound.
    pub async fn start(user: &str, pass: &str, boxes: Vec<(&str, Vec<Msg>)>) -> Result<Self> {
        let inner = Arc::new(Inner {
            user: user.to_string(),
            pass: pass.to_string(),
            state: Mutex::new(State {
                boxes: boxes.into_iter().map(|(n, m)| (n.to_string(), m)).collect(),
                ..State::default()
            }),
        });
        let imap_at = TcpListener::bind(("127.0.0.1", 0)).await?;
        let smtp_at = TcpListener::bind(("127.0.0.1", 0)).await?;
        let (imap_port, smtp_port) = (imap_at.local_addr()?.port(), smtp_at.local_addr()?.port());
        let (a, b) = (inner.clone(), inner.clone());
        let tasks = [
            tokio::spawn(async move {
                while let Ok((s, _)) = imap_at.accept().await {
                    let i = a.clone();
                    // a client that hangs up ends its own session, nothing else
                    tokio::spawn(async move { imap(&i, s).await.ok() });
                }
            }),
            tokio::spawn(async move {
                while let Ok((s, _)) = smtp_at.accept().await {
                    let i = b.clone();
                    tokio::spawn(async move { smtp(&i, s).await.ok() });
                }
            }),
        ];
        Ok(Self {
            imap_port,
            smtp_port,
            inner,
            tasks,
        })
    }

    /// Refuse every login from now on (`true`), the right one too.
    pub fn refuse_logins(&self, on: bool) {
        self.inner.st().refuse = on;
    }

    /// Every IMAP command but the logins, without its tag, in order.
    #[must_use]
    pub fn commands(&self) -> Vec<String> {
        self.inner.st().commands.clone()
    }

    /// How many times a client connected to the SMTP side.
    #[must_use]
    pub fn smtp_sessions(&self) -> usize {
        self.inner.st().smtp_sessions
    }

    /// Every mail the SMTP side took, in order.
    #[must_use]
    pub fn sent(&self) -> Vec<Sent> {
        self.inner.st().sent.clone()
    }
}

impl Drop for MailServer {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

// ─── IMAP ─────────────────────────────────────────────────────────────

fn quoted(arg: &str) -> String {
    arg.trim().trim_matches('"').to_string()
}

async fn imap(i: &Inner, sock: TcpStream) -> Result<()> {
    let (r, mut w) = sock.into_split();
    let mut lines = BufReader::new(r).lines();
    w.write_all(b"* OK stand-in imap ready\r\n").await?;
    let mut signed_in = false;
    let mut selected: Option<String> = None;
    while let Some(line) = lines.next_line().await? {
        let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let (cmd, args) = rest.split_once(' ').unwrap_or((rest, ""));
        let cmd = cmd.to_ascii_uppercase();
        if cmd != "LOGIN" {
            i.st().commands.push(rest.to_string());
        }
        let out: Vec<u8> = match cmd.as_str() {
            "LOGIN" => {
                let (u, p) = args.split_once(' ').unwrap_or((args, ""));
                let (u, p) = (quoted(u), quoted(p));
                signed_in = i.takes(&u, &p);
                if signed_in {
                    format!("{tag} OK LOGIN completed\r\n").into_bytes()
                } else {
                    format!("{tag} NO [AUTHENTICATIONFAILED] invalid login {u}/{p}\r\n")
                        .into_bytes()
                }
            }
            "LOGOUT" => {
                w.write_all(format!("* BYE bye\r\n{tag} OK LOGOUT completed\r\n").as_bytes())
                    .await?;
                return Ok(());
            }
            _ if !signed_in => format!("{tag} NO sign in first\r\n").into_bytes(),
            "SELECT" | "EXAMINE" => {
                let name = quoted(args);
                let count = i.st().boxes.get(&name).map(Vec::len);
                if let Some(n) = count {
                    selected = Some(name);
                    format!("* {n} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 1] ok\r\n* FLAGS (\\Seen \\Flagged)\r\n{tag} OK [READ-WRITE] done\r\n").into_bytes()
                } else {
                    format!("{tag} NO no such mailbox\r\n").into_bytes()
                }
            }
            "UID" => match &selected {
                Some(name) => uid(&mut i.st().boxes, name, tag, args),
                None => format!("{tag} BAD no mailbox selected\r\n").into_bytes(),
            },
            _ => format!("{tag} BAD unknown\r\n").into_bytes(),
        };
        w.write_all(&out).await?;
    }
    Ok(())
}

/// `UID SEARCH | FETCH | STORE` on the mailbox `name`.
fn uid(boxes: &mut BTreeMap<String, Vec<Msg>>, name: &str, tag: &str, args: &str) -> Vec<u8> {
    let (sub, a) = args.split_once(' ').unwrap_or((args, ""));
    let msgs = boxes.entry(name.to_string()).or_default();
    match sub.to_ascii_uppercase().as_str() {
        "SEARCH" => {
            let unseen = a.to_ascii_uppercase().contains("UNSEEN");
            let ids: Vec<String> = msgs
                .iter()
                .filter(|m| !unseen || !m.flags.iter().any(|f| f == "\\Seen"))
                .map(|m| m.uid.to_string())
                .collect();
            format!("* SEARCH {}\r\n{tag} OK done\r\n", ids.join(" ")).into_bytes()
        }
        "FETCH" => {
            let (set, items) = a.split_once(' ').unwrap_or((a, ""));
            let want: Vec<u32> = set.split(',').filter_map(|s| s.parse().ok()).collect();
            let mut out = Vec::new();
            for (n, m) in msgs
                .iter()
                .enumerate()
                .filter(|(_, m)| want.contains(&m.uid))
            {
                out.extend(fetched(n + 1, m, items));
            }
            out.extend(format!("{tag} OK done\r\n").bytes());
            out
        }
        "STORE" => {
            let (set, spec) = a.split_once(' ').unwrap_or((a, ""));
            let flag = spec.split(['(', ')']).nth(1).unwrap_or("").to_string();
            let want: Option<u32> = set.parse().ok();
            let hit = msgs.iter_mut().find(|m| want == Some(m.uid));
            if let Some(m) = hit {
                m.flags.retain(|f| *f != flag);
                if spec.starts_with('+') {
                    m.flags.push(flag);
                }
            }
            format!("{tag} OK done\r\n").into_bytes()
        }
        _ => format!("{tag} BAD unknown\r\n").into_bytes(),
    }
}

/// One message's `FETCH` answer: the items asked for.
fn fetched(n: usize, m: &Msg, items: &str) -> Vec<u8> {
    let mut parts = vec![format!("UID {}", m.uid)];
    if items.contains("FLAGS") {
        parts.push(format!("FLAGS ({})", m.flags.join(" ")));
    }
    if items.contains("RFC822.SIZE") {
        parts.push(format!("RFC822.SIZE {}", m.raw.len()));
    }
    let mut out = format!("* {n} FETCH ({}", parts.join(" ")).into_bytes();
    let literal = if items.contains("BODY.PEEK[HEADER]") {
        let end = m
            .raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map_or(m.raw.len(), |p| p + 4);
        Some(("BODY[HEADER]", &m.raw[..end]))
    } else if items.contains("BODY.PEEK[]") {
        Some(("BODY[]", &m.raw[..]))
    } else {
        None
    };
    if let Some((what, bytes)) = literal {
        out.extend(format!(" {what} {{{}}}\r\n", bytes.len()).bytes());
        out.extend(bytes);
    }
    out.extend(b")\r\n");
    out
}

// ─── SMTP ─────────────────────────────────────────────────────────────

fn address(line: &str, head: usize) -> String {
    let a = line.get(head..).unwrap_or("").trim();
    let a = a.split_whitespace().next().unwrap_or("");
    a.trim_matches(['<', '>']).to_string()
}

async fn smtp(i: &Inner, sock: TcpStream) -> Result<()> {
    i.st().smtp_sessions += 1;
    let (r, mut w) = sock.into_split();
    let mut r = BufReader::new(r);
    w.write_all(b"220 stand-in smtp\r\n").await?;
    let mut signed_in = false;
    let mut cur = Sent::default();
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let l = line.trim_end().to_string();
        let up = l.to_ascii_uppercase();
        let reply = if up.starts_with("EHLO") || up.starts_with("HELO") {
            "250-stand-in\r\n250 AUTH PLAIN\r\n".to_string()
        } else if up.starts_with("AUTH PLAIN") {
            let given = l.split_whitespace().nth(2).unwrap_or("");
            let given = crate::value::b64_decode(given).unwrap_or_default();
            let given = String::from_utf8_lossy(&given).to_string();
            let mut p = given.split('\0').skip(1);
            let (user, pass) = (p.next().unwrap_or(""), p.next().unwrap_or(""));
            signed_in = i.takes(user, pass);
            if signed_in {
                "235 ok\r\n".to_string()
            } else {
                format!("535 5.7.8 bad credentials {pass}\r\n")
            }
        } else if up == "QUIT" {
            w.write_all(b"221 bye\r\n").await?;
            return Ok(());
        } else if !signed_in {
            "530 5.7.0 sign in first\r\n".to_string()
        } else if up.starts_with("MAIL FROM:") {
            cur = Sent {
                from: address(&l, 10),
                ..Sent::default()
            };
            "250 ok\r\n".to_string()
        } else if up.starts_with("RCPT TO:") {
            cur.rcpt.push(address(&l, 8));
            "250 ok\r\n".to_string()
        } else if up == "DATA" {
            w.write_all(b"354 go\r\n").await?;
            loop {
                line.clear();
                if r.read_line(&mut line).await? == 0 {
                    return Ok(());
                }
                if line == ".\r\n" {
                    break;
                }
                cur.data.push_str(&line);
            }
            i.st().sent.push(std::mem::take(&mut cur));
            "250 queued\r\n".to_string()
        } else {
            "250 ok\r\n".to_string()
        };
        w.write_all(reply.as_bytes()).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "me@corp.test";

    async fn server() -> MailServer {
        let inbox = vec![
            Msg::text(1, "ann@corp.test", ME, "Lunch", "At noon?"),
            Msg::with_file(2, "bo@corp.test", ME, "Plan", "see it", ("p.bin", b"abc")),
        ];
        MailServer::start(ME, "right", vec![("INBOX", inbox)])
            .await
            .unwrap()
    }

    /// Every line sent, then all the server said until it hung up.
    async fn say(port: u16, lines: &[&str]) -> String {
        let s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (mut r, mut w) = s.into_split();
        w.write_all((lines.join("\r\n") + "\r\n").as_bytes())
            .await
            .unwrap();
        let mut out = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut r, &mut out)
            .await
            .unwrap();
        String::from_utf8_lossy(&out).to_string()
    }

    #[tokio::test]
    async fn imap_lists_and_serves_a_message_to_the_right_login_only() {
        let m = server().await;
        let ask = |login: &'static str| {
            [
                login,
                "b SELECT \"INBOX\"",
                "c UID SEARCH ALL",
                "d UID FETCH 1 (UID FLAGS BODY.PEEK[])",
                "e LOGOUT",
            ]
        };
        let got = say(m.imap_port, &ask("a LOGIN \"me@corp.test\" \"right\"")).await;
        assert!(got.contains("* SEARCH 1 2\r\n"), "{got}");
        assert!(got.contains("At noon?"), "{got}");
        assert_eq!(
            m.commands().first().map(String::as_str),
            Some("SELECT \"INBOX\"")
        );
        let got = say(m.imap_port, &ask("a LOGIN \"me@corp.test\" \"wrong\"")).await;
        assert!(got.contains("a NO") && got.contains("wrong"), "{got}");
        assert!(!got.contains("At noon?"), "{got}");
    }

    #[tokio::test]
    async fn smtp_keeps_a_mail_of_the_right_login_only() {
        let m = server().await;
        let ask = |pass: &str| {
            let plain = crate::value::b64_encode(format!("\0{ME}\0{pass}").as_bytes());
            [
                "EHLO x".to_string(),
                format!("AUTH PLAIN {plain}"),
                "MAIL FROM:<me@corp.test>".into(),
                "RCPT TO:<ann@corp.test>".into(),
                "DATA".into(),
                "Subject: Hi\r\n\r\nhello\r\n.".into(),
                "QUIT".into(),
            ]
        };
        let lines = ask("wrong");
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let got = say(m.smtp_port, &lines).await;
        assert!(got.contains("535"), "{got}");
        assert!(m.sent().is_empty());
        let lines = ask("right");
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        say(m.smtp_port, &lines).await;
        let sent = m.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].from, ME);
        assert_eq!(sent[0].rcpt, ["ann@corp.test"]);
        assert!(sent[0].data.ends_with("\r\nhello\r\n"), "{:?}", sent[0]);
        assert_eq!(m.smtp_sessions(), 2);
    }
}
