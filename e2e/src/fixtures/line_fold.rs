//! The line summary and the fold (#709), for the free probes E163 and E164.
//!
//! One `ai_chat.tools` chat on the PACKAGED host, its record offering `line_summaries` and
//! folding (`context_strategy: fold`) over a small window, completes through a
//! `vllm_backend` provider whose endpoint is a scripted vLLM mock. The chat's events are
//! watched over the ws face. (The sidebar agent that passes the line on lives in the
//! `fantastic` product, not in the packaged kernel host these probes boot: its units
//! cover it.) NO MODEL: the mock answers each pass from the probe's script, and the
//! chat's own asks by their text — a fold's summariser ask with a summary, a
//! `context_recall` with an empty choice.
//!
//! [`Rig::exchange`] is one person's message and the model's scripted answer;
//! [`Rig::fold_ids`] the folds in the chat's view now; [`Rig::fold`] one fold with its
//! members, read back through `history {fold}` and `recall`.

use super::passes::Watch;
use super::{ask, provider, py_dumps};
use crate::host::{Faces, HostKernel, KernelSpec};
use crate::lines;
use crate::mocks::{Mock, Opts, Provider, DONE as MOCK_DONE};
use crate::value::{cut, short};
use crate::verdict::Checks;
use crate::Result;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

/// The chat and its provider.
pub const AI: &str = "ai";
/// The provider the chat completes through.
pub const PROV: &str = "prov_ai";
/// The model name.
pub const MODEL: &str = "mock-scripted";
/// The answer that ends a chain.
pub const DONE: &str = MOCK_DONE;
/// The summariser's ask when the stretch has no line.
pub const FOLD_ASK: &str = "Write a summary of a part of our conversation";
/// The summariser's ask for the body alone (a line titles the fold).
pub const BODY_ASK: &str = "Its title is written already";
/// The summariser's ask for a title line first.
pub const TITLED_ASK: &str = "First line: a one-sentence title";
/// A `context_recall`'s ask.
pub const RECALL_ASK: &str = "You are rebuilding your own working context";
/// A small window: a fold comes after about ten exchanges of FILLER.
pub const WINDOW: u64 = 6000;
/// The output reserve.
pub const RESERVE: u64 = 500;
/// A person's filler message length.
pub const FILLER: usize = 1600;

/// `{"name":"line_summary","arguments":{"text":"…"}}`.
#[must_use]
pub fn line(text: &str) -> String {
    crate::ai::grammar::render("line_summary", &serde_json::json!({"text": text}))
}

/// The chat messages of a request: a recorded pass body, or a body itself.
#[must_use]
pub fn messages(req: &Value) -> Vec<Value> {
    let body = if req.get("messages").is_some() {
        req
    } else {
        &req["body"]
    };
    body["messages"].as_array().cloned().unwrap_or_default()
}

/// A message's text: a string, or the text of its content blocks.
#[must_use]
pub fn content_of(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|b| b.is_object())
            .map(|b| b["text"].as_str().unwrap_or(""))
            .collect(),
        _ => String::new(),
    }
}

/// The text of the chat's own ask (a fold's summariser, a `context_recall`) when `req`
/// is one, else "": the ask's words are in its messages, never in a message of the chat.
#[must_use]
pub fn own_ask(req: &Value) -> String {
    let text = messages(req)
        .iter()
        .map(content_of)
        .collect::<Vec<_>>()
        .join("\n");
    if text.contains(FOLD_ASK) || text.contains(RECALL_ASK) {
        text
    } else {
        String::new()
    }
}

/// The messages of a request as JSON text, `, ` and `: ` separators, non-ASCII kept.
#[must_use]
pub fn blob(req: &Value) -> String {
    py_dumps(&Value::Array(messages(req)))
}

/// A person's message of FILLER characters, distinct per tag.
#[must_use]
pub fn filler(tag: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut size = 0;
    let mut i = 0;
    while size < FILLER {
        let w = format!("{tag}w{i}");
        size += w.chars().count() + 1;
        words.push(w);
        i += 1;
    }
    words.join(" ")
}

/// One fold's member.
#[derive(Debug, Clone)]
pub struct Member {
    /// The row id.
    pub id: i64,
    /// Its chat role.
    pub role: Option<String>,
    /// The text read back by `recall`.
    pub content: String,
}

/// One fold with its members.
#[derive(Debug, Clone)]
pub struct Fold {
    /// Its id.
    pub id: i64,
    /// Its title.
    pub title: Option<String>,
    /// Its summary.
    pub summary: String,
    /// Its members.
    pub members: Vec<Member>,
    /// The head's own `members` count.
    pub refs: Value,
}

/// The rig: a host kernel, the scripted mock, the chat, the checks.
pub struct Rig {
    /// The host kernel.
    pub hk: HostKernel,
    /// The scripted vLLM.
    pub mock: Mock,
    /// What every probe check was.
    pub checks: Checks,
    /// The chat's events (after [`Rig::wire`]).
    pub chat_ev: Option<Watch>,
}

impl Rig {
    /// Boot the kernel and the mock; the summariser answers `summary_body` (and
    /// `summary_title` first when the stretch has no line).
    ///
    /// # Errors
    /// A kernel that does not boot, a mock that does not bind.
    pub async fn new(
        spec: &KernelSpec,
        work: &Path,
        summary_body: &str,
        summary_title: &str,
    ) -> Result<Self> {
        let hk = HostKernel::boot_with(
            spec,
            work,
            Faces {
                reach: [AI, PROV, "memory", "creds"].map(String::from).to_vec(),
                ..Faces::default()
            },
        )
        .await?;
        let mock = Mock::start_with(
            Provider::Vllm,
            MODEL,
            Opts {
                sized: true,
                ..Opts::default()
            },
        )
        .await?;
        let (body, title) = (summary_body.to_string(), summary_title.to_string());
        mock.set_responder(move |req| own_asks(req, &body, &title));
        Ok(Self {
            hk,
            mock,
            checks: Checks::new(),
            chat_ev: None,
        })
    }

    /// The chat's own asks to a body's text: the summariser's, a recall's.
    #[must_use]
    pub fn asks(&self, marker: &str) -> Vec<String> {
        self.mock
            .passes()
            .iter()
            .map(|e| own_ask(&e.body_or_empty()))
            .filter(|a| a.contains(FOLD_ASK) && a.contains(marker))
            .collect()
    }

    /// One check, printed and kept.
    pub fn need(&mut self, cond: bool, what: impl Into<String>) -> bool {
        self.checks.need(cond, what)
    }

    /// Create the provider and the chat, and watch the chat's events.
    ///
    /// # Errors
    /// A transport failure or a create the kernel refuses.
    pub async fn wire(&mut self) -> Result<()> {
        // Each holds its own lines; the store and the provider keep no list. The legs
        // reach both by position (`rest`) or by the `ws` line on `rest`.
        let rec = self
            .hk
            .create(
                json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV,
                           "endpoint": self.mock.url(), "model": MODEL,
                           "context_window": 262_144, "kv_slots": 4, "kv_overflow": "evict",
                           "memory_store_id": "memory", "can": {"memory": lines::all()}}),
            )
            .await?;
        self.need(
            rec["id"] == PROV,
            format!("create {PROV}: {}", short(&rec, 200)),
        );
        let rec = self
            .hk
            .create(
                json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI,
                           "provider_id": PROV, "model": MODEL, "context_window": WINDOW,
                           "output_reserve": RESERVE, "context_strategy": "fold",
                           "line_summaries": true, "system_prompt": "You are a test chat.",
                           "memory_store_id": "memory",
                           "can": {"memory": lines::all(), PROV: provider()}}),
            )
            .await?;
        self.need(
            rec["id"] == AI,
            format!("create {AI}: {}", short(&rec, 200)),
        );
        self.chat_ev = Some(Watch::start(self.hk.port, AI).await?);
        Ok(())
    }

    /// Wait (bounded) until the chat is quiet.
    pub async fn idle(&self, bound: f64) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(bound);
        while Instant::now() < end {
            if self.hk.quiet(&[AI]).await.unwrap_or(false) {
                return true;
            }
            super::sleep_ms(50).await;
        }
        false
    }

    /// How many of the mock's requests were the chat's passes (not its own asks).
    #[must_use]
    pub fn answered(&self) -> usize {
        self.mock
            .passes()
            .iter()
            .filter(|e| own_ask(&e.body_or_empty()).is_empty())
            .count()
    }

    /// One person's message and the model's scripted answer, then the chain settles.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn exchange(&mut self, text: &str, reply: &str) -> Result<()> {
        let before = self.answered();
        self.mock.reply(&[reply]);
        let out = self
            .hk
            .send(
                AI,
                json!({"type": "send", "client_id": "cli", "text": text}),
            )
            .await?;
        if crate::value::truthy(&out["error"]) {
            self.need(false, format!("the send is accepted: {}", short(&out, 200)));
        }
        let end = Instant::now() + Duration::from_secs(60);
        while self.answered() <= before && Instant::now() < end {
            super::sleep_ms(50).await;
        }
        if self.answered() <= before {
            let n = self.answered();
            self.need(
                false,
                format!("the scripted answer is asked for: {n} passes"),
            );
        }
        if !self.idle(60.0).await {
            self.need(false, "the chain settles");
        }
        Ok(())
    }

    /// Set fields of the chat's record.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn update(&mut self, fields: Value) -> Result<()> {
        let root = self.hk.root_id.clone();
        let mut call = json!({"type": "update_agent", "id": AI});
        if let (Some(m), Some(f)) = (call.as_object_mut(), fields.as_object()) {
            m.extend(f.clone());
        }
        let r = self.hk.send(&root, call).await?;
        if r["updated"] != true {
            self.need(
                false,
                format!("the chat's record takes {fields}: {}", short(&r, 200)),
            );
        }
        Ok(())
    }

    async fn window(&mut self, w: u64) -> Result<()> {
        let root = self.hk.root_id.clone();
        let r = self
            .hk
            .send(
                &root,
                json!({"type": "update_agent", "id": AI, "context_window": w}),
            )
            .await?;
        if r["updated"] != true {
            self.need(
                false,
                format!("the chat's window set to {w}: {}", short(&r, 200)),
            );
        }
        Ok(())
    }

    /// Every row of a `history` ask, page by page (`next` → `after`), and the first page.
    ///
    /// READ UNDER A WIDE WINDOW: a page answers under the chat's inline cap (an eighth of
    /// its budget), and in the 6000 token window one row's digest — an answer's
    /// `attributes.parts` — is over it, which ends the paging there. The window is widened
    /// for the read and set back before the next pass.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn pages(&mut self, a: &Value) -> Result<(Vec<Value>, Value)> {
        self.window(262_144).await?;
        let read = async {
            let mut q = ask("history", &json!({"limit": 500}));
            if let (Some(m), Some(x)) = (q.as_object_mut(), a.as_object()) {
                m.extend(x.clone());
            }
            let first = self.hk.send(AI, q.clone()).await?.data;
            let mut rows: Vec<Value> = first["rows"].as_array().cloned().unwrap_or_default();
            let mut h = first.clone();
            // the newest page first; `next` pages back (`before`), so each older
            // page goes in front and the rows stay oldest first
            while !h["next"].is_null() {
                let mut q2 = q.clone();
                q2["before"] = h["next"].clone();
                h = self.hk.send(AI, q2).await?.data;
                let mut got = h["rows"].as_array().cloned().unwrap_or_default();
                if got.is_empty() {
                    break;
                }
                got.extend(rows);
                rows = got;
            }
            Ok::<_, crate::Error>((rows, first))
        };
        let got = read.await;
        self.window(WINDOW).await?;
        let (rows, first) = got?;
        if let Some(t) = first["total"].as_u64() {
            if rows.len() as u64 != t {
                self.need(
                    false,
                    format!("history {a}: {} rows paged of {t}", rows.len()),
                );
            }
        }
        Ok((rows, first))
    }

    /// Every row of the chat's view.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn history(&mut self) -> Result<Vec<Value>> {
        Ok(self.pages(&json!({})).await?.0)
    }

    /// The folds in the chat's view now: the ids its last projection shows
    /// (`context_status`) that `history {fold}` opens as a fold (a fold has no chat
    /// role, so the plain `history` lists only messages).
    ///
    /// # Errors
    /// A transport failure.
    pub async fn fold_ids(&self) -> Result<Vec<i64>> {
        let cs = self.hk.send(AI, json!({"type": "context_status"})).await?;
        let mut out = Vec::new();
        for i in cs["last_projection"]["view_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
        {
            let h = self
                .hk
                .send(AI, json!({"type": "history", "fold": i, "limit": 1}))
                .await?;
            if h["fold"]["kind"] == "fold" {
                out.push(i);
            }
        }
        Ok(out)
    }

    /// One fold with its members.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn fold(&mut self, fid: i64) -> Result<Fold> {
        let (rows, h) = self.pages(&json!({"fold": fid})).await?;
        let head = &h["fold"];
        let mut members = Vec::new();
        for r in &rows {
            let got = self
                .hk
                .send(AI, json!({"type": "recall", "id": r["id"]}))
                .await?;
            let first = got["messages"]
                .as_array()
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or(json!({}));
            let content = match &first["content"] {
                Value::Null => String::new(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            members.push(Member {
                id: r["id"].as_i64().unwrap_or(-1),
                role: r["role"].as_str().map(str::to_string),
                content,
            });
        }
        Ok(Fold {
            id: fid,
            title: head["title"].as_str().map(str::to_string),
            summary: head["summary"].as_str().unwrap_or("").to_string(),
            members,
            refs: head["members"].clone(),
        })
    }

    /// Passes `step(k)` (k = 0, 1, …) until a fold not in `known` lands; its id.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn until_fold(
        &mut self,
        label: &str,
        known: &mut HashSet<i64>,
        step: &mut (dyn FnMut(usize) -> (String, String) + Send),
    ) -> Result<Option<i64>> {
        const LIMIT: usize = 40;
        for k in 0..LIMIT {
            let (text, reply) = step(k);
            self.exchange(&text, &reply).await?;
            let fresh: Vec<i64> = self
                .fold_ids()
                .await?
                .into_iter()
                .filter(|f| !known.contains(f))
                .collect();
            if !fresh.is_empty() {
                println!("  info {label}: a fold after {} passes: {fresh:?}", k + 1);
                known.extend(fresh.iter().copied());
                return Ok(Some(fresh[0]));
            }
        }
        let rows = self.history().await?;
        let passes = self.mock.passes();
        let sizes: Vec<usize> = passes
            .iter()
            .map(|t| blob(&t.body_or_empty()).chars().count())
            .collect();
        let tail = &sizes[sizes.len().saturating_sub(3)..];
        let cs = self.hk.send(AI, json!({"type": "context_status"})).await?;
        let last = passes
            .last()
            .map(|t| t.body_or_empty()["stream_options"].clone());
        println!(
            "  info {label}: {} rows, {} requests, last request sizes {tail:?}, context {}, usage {:?}",
            rows.len(),
            passes.len(),
            cut(&cs.to_string(), 600),
            last
        );
        self.need(false, format!("{label}: a fold within {LIMIT} passes"));
        Ok(None)
    }

    /// The latest line the stretch's answers write, by member id.
    #[must_use]
    pub fn last_line(members: &[Member]) -> Option<String> {
        let mut sorted: Vec<&Member> = members.iter().collect();
        sorted.sort_by_key(|m| m.id);
        let mut out = None;
        for m in sorted {
            if m.role.as_deref() == Some("assistant") {
                let last = crate::ai::grammar::scan(&m.content)
                    .into_iter()
                    .filter(|f| f.closed)
                    .filter_map(|f| f.json.ok())
                    .filter(|v| v["name"] == "line_summary")
                    .filter_map(|v| v["arguments"]["text"].as_str().map(str::to_string))
                    .next_back();
                if let Some(t) = last {
                    out = Some(t.split_whitespace().collect::<Vec<_>>().join(" "));
                }
            }
        }
        out
    }

    /// The chat's `reflect` `line_summary`.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn reflect_line(&self) -> Result<Value> {
        let r = self.hk.send(AI, json!({"type": "reflect"})).await?;
        Ok(crate::value::or_empty(&r["line_summary"]))
    }

    /// Stop the kernel and the mock.
    pub async fn close(&mut self) {
        self.hk.close().await;
        self.mock.stop();
    }
}

fn own_asks(req: &Value, body: &str, title: &str) -> Option<String> {
    let ask = own_ask(req);
    if ask.contains(FOLD_ASK) {
        // the body alone when the stretch has its line; a title line first otherwise
        return Some(if ask.contains(BODY_ASK) {
            body.to_string()
        } else {
            format!("{title}\n\n{body}")
        });
    }
    if ask.contains(RECALL_ASK) {
        return Some("{}".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_one_of_the_chats_own_asks_only_by_its_words() {
        let ask = json!({"messages": [{"role": "user", "content": format!("x {FOLD_ASK} y")}]});
        assert!(own_ask(&ask).contains(FOLD_ASK));
        let blocks = json!({"body": {"messages": [{"role": "user", "content": [{"type": "text", "text": RECALL_ASK}]}]}});
        assert!(own_ask(&blocks).contains(RECALL_ASK));
        assert_eq!(
            own_ask(&json!({"messages": [{"role": "user", "content": "hello"}]})),
            ""
        );
        assert_eq!(own_asks(&ask, "B", "T").as_deref(), Some("T\n\nB"));
        let body_only = json!({"messages": [{"content": format!("{FOLD_ASK} {BODY_ASK}")}]});
        assert_eq!(own_asks(&body_only, "B", "T").as_deref(), Some("B"));
    }

    #[test]
    fn filler_is_distinct_and_sized() {
        let f = filler("a1");
        assert!(f.chars().count() >= FILLER && f.chars().count() < FILLER + 20);
        assert_ne!(filler("a1"), filler("a2"));
    }

    #[test]
    fn the_latest_line_of_the_stretch() {
        let m = |id, role: &str, content: &str| Member {
            id,
            role: Some(role.into()),
            content: content.into(),
        };
        let ms = [
            m(5, "assistant", &line("two  words")),
            m(2, "assistant", &line("first")),
            m(3, "user", &line("no")),
        ];
        assert_eq!(Rig::last_line(&ms).as_deref(), Some("two words"));
        assert_eq!(Rig::last_line(&[m(1, "assistant", "none")]), None);
    }

    #[test]
    fn a_blob_has_spaced_separators() {
        let r = json!({"messages": [{"role": "user", "content": "é"}]});
        assert_eq!(blob(&r), "[{\"role\": \"user\", \"content\": \"é\"}]");
    }
}
