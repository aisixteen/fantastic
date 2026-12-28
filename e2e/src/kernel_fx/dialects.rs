//! A SCRIPTED CHAT PER CALL FORM (#1313): the kernel's own `ai_chat.tools` over a
//! `vllm_backend` whose model is a mock that writes and reads one [`Form`].

use super::{content_text, idle, messages};
use crate::ai::forms::{Form, FORMS};
use crate::ai::header;
use crate::fixtures::provider;
use crate::host::HostKernel;
use crate::lines::all;
use crate::mocks::{newest_message, Mock, Request};
use crate::value::{cut, short, truthy};
use crate::Result;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long one step of a chat may take before the test fails.
const STEP: Duration = Duration::from_secs(60);

/// A chat whose model speaks `form`, and the model.
pub struct Chat {
    /// The chat's id.
    pub id: String,
    /// The form.
    pub form: Form,
    /// The model.
    pub model: Mock,
    next: Arc<Mutex<Option<String>>>,
}

/// The provider's id of the chat `id`.
#[must_use]
pub fn provider_of(id: &str) -> String {
    format!("{id}_prov")
}

/// Every reply header in the user messages of `req`.
fn replies(req: &Request) -> usize {
    users(req)
        .iter()
        .map(|t| t.matches(header::header("reply")).count())
        .sum()
}

/// The user messages of `req`, as text.
#[must_use]
pub fn users(req: &Request) -> Vec<String> {
    messages(req)
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| content_text(&m["content"]))
        .collect()
}

impl Chat {
    /// Make the chat `id` with its provider under `rest`; `can` is its lines beside those on
    /// its store and its provider, `fields` more of its record.
    ///
    /// # Errors
    /// A create the kernel refuses, or no port for the mock.
    pub async fn open(
        hk: &HostKernel,
        form: Form,
        id: &str,
        can: Value,
        fields: Value,
    ) -> Result<Self> {
        let model = Mock::vllm(form.model).await?;
        let prov = provider_of(id);
        let made = hk
            .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": prov,
                           "endpoint": model.url(), "model": form.model, "context_window": 262_144, "kv_slots": 4,
                           "kv_overflow": "evict", "memory_store_id": "memory", "can": {"memory": all()}}))
            .await?;
        if made["id"] != prov.as_str() {
            return Err(format!("create {prov}: {}", short(&made, 300)).into());
        }
        let mut lines = can.as_object().cloned().unwrap_or_default();
        lines.insert("memory".into(), all());
        lines.insert(prov.clone(), provider());
        let mut rec: Map<String, Value> = fields.as_object().cloned().unwrap_or_default();
        for (k, v) in [
            ("parent_id", json!("rest")),
            ("handler_module", json!("ai_chat.tools")),
            ("id", json!(id)),
            ("provider_id", json!(prov)),
            ("model", json!(form.model)),
            ("context_window", json!(262_144)),
            ("memory_store_id", json!("memory")),
            ("can", Value::Object(lines)),
        ] {
            rec.insert(k.into(), v);
        }
        if let Some(f) = form.call_form() {
            rec.insert("call_form".into(), json!(f));
        }
        let made = hk.create(Value::Object(rec)).await?;
        if made["id"] != id {
            return Err(format!("create {id}: {}", short(&made, 300)).into());
        }
        let mut chat = Self {
            id: id.into(),
            form,
            model,
            next: Arc::default(),
        };
        chat.speak(form);
        Ok(chat)
    }

    /// The model writes and reads `form` from now on. Asked after a restart which rows of its
    /// history it wants in full, it wants all.
    pub fn speak(&mut self, form: Form) {
        let script = self.next.clone();
        self.form = form;
        self.model.set_responder(move |req| {
            let asked = newest_message(req);
            if asked.contains("expand") {
                let ids: Vec<Value> = asked
                    .lines()
                    .filter_map(|l| l.split_once(" · ")?.0.parse::<i64>().ok())
                    .map(Value::from)
                    .collect();
                if !ids.is_empty() {
                    return Some(form.value(&json!({"expand": ids, "why": "all of it"})));
                }
            }
            Some(
                script
                    .lock()
                    .expect("script")
                    .take()
                    .unwrap_or_else(|| crate::mocks::DONE.to_string()),
            )
        });
    }

    /// The openers of other forms in what the newest request holds, with the text around them:
    /// none, when the chat reads its own form only.
    #[must_use]
    pub fn slips(&self) -> Vec<String> {
        let all: Vec<String> = self
            .last()
            .iter()
            .flat_map(messages)
            .map(|m| content_text(&m["content"]))
            .collect();
        // a tag of the `minimax_m3` form is a plain one behind its mark (whose first char a text
        // writes as an entity): of its own form
        let own = self.form.opener();
        let mark = own.find("[<").map_or("", |i| &own[1..=i]);
        let mut text = all.join("\n");
        if !mark.is_empty() {
            text = text.replace(&format!("{mark}<"), "");
        }
        FORMS
            .iter()
            .filter(|f| f.id != self.form.id && !self.form.opener().contains(f.opener()))
            .filter_map(|f| {
                let at = text.find(f.opener())?;
                Some(format!("{}: {}", f.id, cut(&text[at..], 200)))
            })
            .collect()
    }

    /// The chat is told something; its model answers `answer`, then ends every later pass.
    /// Returns when the replies to `calls` calls are in a request and the chat is idle.
    ///
    /// # Errors
    /// A send that is refused, or a step that does not end in time (what the model last read is told).
    pub async fn step(&self, hk: &HostKernel, answer: String, calls: usize) -> Result<()> {
        let (seen, had) = (
            self.model.pass_count(),
            self.last().as_ref().map_or(0, replies),
        );
        *self.next.lock().expect("script") = Some(answer);
        let ack = hk
            .send(
                &self.id,
                json!({"type": "send", "client_id": "cli", "text": "Go on."}),
            )
            .await?;
        if truthy(&ack["error"]) {
            return Err(format!("{}: the send: {}", self.id, short(&ack, 300)).into());
        }
        let got = |m: &Mock| {
            let p = m.passes();
            p.len() > seen && (calls == 0 || p.last().map_or(0, replies) >= had + calls)
        };
        self.model.until(got, STEP).await;
        let ok = got(&self.model);
        if !ok || !idle(hk, &[self.id.as_str()], STEP).await? {
            let last = self
                .last()
                .map(|r| users(&r).join("\n--\n"))
                .unwrap_or_default();
            return Err(format!(
                "{}: the step does not end; the model last read: {}",
                self.id,
                cut(&last, 3000)
            )
            .into());
        }
        Ok(())
    }

    /// The newest request of the chat.
    #[must_use]
    pub fn last(&self) -> Option<Request> {
        self.model.passes().pop()
    }

    /// Everything the model read in the user messages of the newest request.
    #[must_use]
    pub fn read(&self) -> String {
        self.last()
            .map(|r| users(&r).join("\n"))
            .unwrap_or_default()
    }

    /// The newest reply to `verb` of `target` as the model reads it, up to the next header.
    #[must_use]
    pub fn reply(&self, target: &str, verb: &str) -> String {
        let text = self.read();
        let head = header::header("reply");
        text.split(head)
            .skip(1)
            .filter(|r| {
                r.lines()
                    .next()
                    .is_some_and(|l| l.contains(&format!("{target} {verb}")))
            })
            .last()
            .map(|r| r.split_once('\n').map_or(r, |(_, b)| b).to_string())
            .unwrap_or_default()
    }
}

/// A program agent's create fields, the agent named `name`: `code` in the folder `name`
/// under `work`, beside the reference helper, answering `verbs`; its exec agent and its
/// file agent (over the work folder, `work`) are made with it ([`crate::pyexec::bridged`]).
///
/// # Errors
/// A file that cannot be written, or no interpreter.
pub fn program(work: &std::path::Path, name: &str, code: &str, verbs: &Value) -> Result<Value> {
    const HELPER: &str = include_str!(
        "../../../src/lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py"
    );
    let folder = work.join(name);
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("fantastic_agent.py"), HELPER)?;
    std::fs::write(folder.join("agent.py"), code)?;
    Ok(crate::pyexec::bridged(
        json!({"parent_id": "rest", "handler_module": "py_agent.tools",
              "command": crate::pyexec::python()?.display().to_string(), "args": ["agent.py"],
              "verbs": verbs}),
        name,
        &folder.display().to_string(),
        ".",
        name,
    ))
}
