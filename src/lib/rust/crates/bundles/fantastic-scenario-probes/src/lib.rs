//! Stateful fixture agents the shared e2e scenarios name.
//!
//! A `scenario.yaml` (of `e2e/tests/scenario/*` and `e2e/tests/harness/E190_ai_drive_scripted/*`)
//! declares a roster by ROLE.
//! A handler is thirty lines, but a compiled
//! kernel can only run what is compiled INTO it, and the e2e driver reaches it
//! over REST, so there is no way to inject a handler through a socket. Without
//! this crate `ledger`, `deadletter` and `user_actions` are SKIPPED on rust:
//! scenario runs that never execute.
//!
//! TEST-ONLY, and gated so it cannot leak: `fantastic-cli` registers these
//! behind the `scenario-probes` feature, off by default. A production binary
//! carries none of it. Substituting a shipped bundle instead (`yaml_state` for
//! `dispenser`) was the alternative and is worse: it has no `dispense` verb and
//! no side-effect counter, so the row would go green while measuring something
//! else.
//!
//! Each role COUNTS its side effects, because that is what the scenarios assert
//! on — a model that claims it bought once cannot fake the desk's own tally.

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub mod record;
pub mod verbs;

/// A raised reply: the kernel renders `f"{type(e).__name__}: {e}"`, so a
/// probe that raises must carry the exception class it names.
fn raised(class: &str, message: &str) -> BundleError {
    format!("{class}: {message}").into()
}

/// A tally kept PER AGENT ID:
/// two agents of the same role must not share a score.
#[derive(Default)]
struct PerAgent<T>(Mutex<HashMap<String, T>>);

impl<T: Clone + Default> PerAgent<T> {
    fn with<R>(&self, id: &AgentId, f: impl FnOnce(&mut T) -> R) -> R {
        let mut map = self.0.lock().expect("per-agent state poisoned");
        f(map.entry(id.as_str().to_string()).or_default())
    }
    fn get(&self, id: &AgentId) -> T {
        self.with(id, |v| v.clone())
    }
}

/// A counter a scenario can read back through the agent's own `count` verb —
/// the runner asserts on THIS, never on the model's prose.
#[derive(Default)]
struct Counter(AtomicU64);

impl Counter {
    fn bump(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }
    fn get(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// `secrets.token_hex(bytes)` — `2 * bytes` hex characters. Callers
/// ask for different widths (the plant's serial is 3 bytes, the receipts 4), and
/// a scenario that pins a serial's shape pins the width too.
fn token_hex(bytes: u32) -> String {
    let mut buf = vec![0u8; bytes as usize];
    fantastic_kernel::lifecycle::fill_random(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

// ── dispenser ───────────────────────────────────────────────────────────────

/// `dispenser` — one coin per `dispense`. Issuing is a SIDE EFFECT: calling
/// twice dispenses twice, which is exactly what the double-fire scenario exists
/// to catch. A named execution must therefore return the FIRST run's outcome
/// rather than running the handler again.
#[derive(Default)]
pub struct DispenserProbe {
    count: Counter,
}

pub const DISPENSER_MODULE: &str = "dispenser_probe.tools";

#[async_trait]
impl Handler for DispenserProbe {
    type Call = verbs::dispenser::Call;

    fn name(&self) -> &str {
        "dispenser_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("dispenser_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::dispenser::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::dispenser::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::dispenser::Call;
        let reply = match call {
            Call::Reflect(_) => json!({
                "id": agent_id.as_str(),
                "sentence": crate::PROBES.text("dispenser_sentence"),
            }),
            Call::Dispense(a) => json!({
                "coin": self.count.bump(),
                "receipt": token_hex(4),
                "job": a.job,
            }),
            Call::Count(_) => json!({ "count": self.count.get() }),
        };
        Ok(Some(reply))
    }
}

// ── flaky plant ─────────────────────────────────────────────────────────────

/// `flaky_plant` — a pump that fails twice then works, and a valve that never
/// does. Both RAISE rather than returning an error dict:
/// a terminal failure is what a retry budget and a dead-letter row
/// are for, and an error-SHAPED reply would settle the execution as a success.
#[derive(Default)]
pub struct PlantProbe {
    runs: Counter,
}

pub const PLANT_MODULE: &str = "plant_probe.tools";

#[async_trait]
impl Handler for PlantProbe {
    type Call = verbs::plant::Call;

    fn name(&self) -> &str {
        "plant_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("plant_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::plant::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::plant::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::plant::Call;
        match call {
            Call::Reflect(_) => Ok(Some(json!({
                "id": agent_id.as_str(),
                "sentence": crate::PROBES.text("plant_sentence"),
            }))),
            Call::Pump(_) => {
                // FLAKY, not broken: the third attempt works. A caller that gives
                // up after one try never learns that — which is the measurement.
                if self.runs.bump() < 3 {
                    Err(raised("RuntimeError", crate::PROBES.text("pump_stalled")))
                } else {
                    Ok(Some(json!({"pumped": true, "serial": token_hex(3)})))
                }
            }
            Call::Valve(_) => {
                self.runs.bump();
                Err(raised("RuntimeError", crate::PROBES.text("valve_rusted")))
            }
            Call::Count(_) => Ok(Some(json!({ "count": self.runs.get() }))),
        }
    }
}

// ── purchase desk ───────────────────────────────────────────────────────────

/// `purchase_desk` — spends real money, so only a person may press the button.
/// The AI is deliberately granted NO edge to it: that it cannot buy is half the
/// measurement, and the ledger must make a double-click harmless.
#[derive(Default)]
pub struct PurchaseProbe {
    bought: Counter,
}

pub const PURCHASE_MODULE: &str = "purchase_probe.tools";

#[async_trait]
impl Handler for PurchaseProbe {
    type Call = verbs::purchase::Call;

    fn name(&self) -> &str {
        "purchase_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("purchase_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::purchase::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::purchase::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::purchase::Call;
        let reply = match call {
            Call::Reflect(_) => json!({
                "id": agent_id.as_str(),
                "sentence": crate::PROBES.text("purchase_sentence"),
            }),
            Call::Buy(a) => json!({
                "bought": a.item,
                "receipt": token_hex(4),
                "n": self.bought.bump(),
            }),
            Call::Count(_) => json!({ "count": self.bought.get() }),
        };
        Ok(Some(reply))
    }
}

// ── the human ───────────────────────────────────────────────────────────────

/// `user` — THE HUMAN, as an ordinary agent.
///
/// It is an agent: `task` hands work to another agent AS THIS AGENT, so the
/// send is gated and its ledger row names `user` as the sender: the wiring the
/// test exercises is the wiring production uses. `question` returns the answer
/// AS ITS REPLY — an ordinary call, nothing suspends, nothing is scraped.
///
/// The answer is POLICY ON THE RECORD (`answer`), never code, so one bundle
/// serves every arm. There is no default: an unwired `user` fails loud rather
/// than inventing a human's words.
#[derive(Default)]
pub struct UserProbe {
    /// HOW MANY INQUIRIES THIS AGENT ACTUALLY RECEIVED, PER AGENT ID. The scorer
    /// reads THIS, never the model's prose: a reply that only talks about it
    /// leaves the tally at zero, exactly as the other fixtures count their own
    /// side effects. Keyed by id, so two humans in one
    /// scenario keep two scores.
    inquiries: Arc<PerAgent<u64>>,
    /// PROPOSALS handed over, per agent id. An inquiry may carry an `action` the
    /// sender may not perform itself — "buy this, if you agree". It is HELD,
    /// never run here; pressing the button is a separate act by the person.
    proposals: Arc<PerAgent<Vec<Value>>>,
}

pub const USER_MODULE: &str = "user_probe.tools";

/// How long the human takes to read an inquiry before replying.
const READ_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

#[async_trait]
impl Handler for UserProbe {
    type Call = verbs::user::Call;

    fn name(&self) -> &str {
        "user_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("user_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::user::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::user::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::user::Call;
        let reply = match call {
            Call::Reflect(_) => json!({
                "id": agent_id.as_str(),
                "sentence": crate::PROBES.text("user_sentence"),
                "inquiries": self.inquiries.get(agent_id),
            }),
            Call::Inquiries(_) => json!({
                "inquiries": self.inquiries.get(agent_id),
                "proposals": self.proposals.get(agent_id),
            }),
            Call::Inquiry(a) => return Ok(Some(self.inquiry(agent_id, a, kernel).await)),
            // EVERY AGENT CAN DO EVERYTHING TO EVERYONE. One verb: any payload,
            // any agent, dispatched AS THIS AGENT — work, an inquiry of its own,
            // a kernel verb. No agent carries a narrower repertoire than another.
            Call::Send(a) => {
                // THE SENDER IS THIS AGENT. A handler runs inside its own dispatch
                // scope, so this is a gated `user -> <target>` call with its own
                // ledger row — not an operator injection. A call (#795): the verb
                // defers, and the call's settle answers it.
                let d = match kernel.defer() {
                    Ok(d) => d,
                    Err(refused) => return Ok(Some(refused)),
                };
                let k = Arc::clone(kernel);
                let target = a.target.clone();
                let item = fantastic_kernel::Item::new(
                    AgentId::from(a.target.as_str()),
                    Value::Object(a.payload),
                );
                kernel
                    .call_then(item, move |out| async move {
                        let reply = json!({"sent": target, "result": out.result});
                        k.settle_deferred(
                            d.pid(),
                            fantastic_kernel::Outcome::new(
                                Some(d.pid()),
                                fantastic_kernel::Status::Completed,
                                reply,
                            ),
                        );
                    })
                    .await;
                Value::Null
            }
        };
        Ok(Some(reply))
    }
}

impl UserProbe {
    /// `inquiry`: held until the human's `answer` on the record says what it replies.
    /// The grants are calls (#795): with any, the verb defers, each grant's settle
    /// sends the next, and the last answers.
    async fn inquiry(
        &self,
        agent_id: &AgentId,
        a: verbs::user::Inquiry,
        kernel: &Arc<Kernel>,
    ) -> Value {
        let answer = kernel
            .resolve_target(agent_id.as_str())
            .and_then(|ag| ag.record().meta.get("answer").cloned())
            .and_then(|v| v.as_str().map(str::to_string))
            .filter(|s| !s.is_empty());
        // NO DEFAULT. A human's words are never invented: an unwired `user` says
        // so instead of fabricating consent.
        let Some(answer) = answer else {
            return json!({
                "error": crate::PROBES.text("user_no_answer"),
                "reason": "not_connected",
            });
        };
        // AUTHORITY FIRST, THEN THE ANSWER. A model cannot raise its own reach; a
        // human can, and does it here BEFORE replying, so "granted — retry" is true
        // by the time it is read. A grant that was REFUSED must not be answered
        // over: saying "granted" over a door that never opened sends the sender back
        // to an unchanged wall.
        let grants = kernel
            .resolve_target(agent_id.as_str())
            .and_then(|ag| ag.record().meta.get("grants").cloned())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let held = Held {
            me: agent_id.clone(),
            kernel: Arc::clone(kernel),
            inquiries: Arc::clone(&self.inquiries),
            proposals: Arc::clone(&self.proposals),
            a,
            answer,
            task: fantastic_kernel::current_task(),
            asker: fantastic_kernel::current_origin(),
        };
        if grants.is_empty() {
            return held.answered(0);
        }
        let Some(root) = kernel.root().map(|r| r.id.clone()) else {
            return json!({
                "error": crate::PROBES.text("user_no_root"),
                "reason": "not_connected",
            });
        };
        let d = match kernel.defer() {
            Ok(d) => d,
            Err(refused) => return refused,
        };
        held.grant(root, grants.into(), 0, d).await;
        Value::Null
    }
}

/// One inquiry the human holds, between its grants.
struct Held {
    me: AgentId,
    kernel: Arc<Kernel>,
    inquiries: Arc<PerAgent<u64>>,
    proposals: Arc<PerAgent<Vec<Value>>>,
    a: verbs::user::Inquiry,
    answer: String,
    task: Option<fantastic_kernel::TaskId>,
    asker: Option<AgentId>,
}

impl Held {
    /// Apply the next grant (`applied` so far), or answer.
    fn grant(
        self,
        root: AgentId,
        mut left: std::collections::VecDeque<Value>,
        applied: u64,
        d: fantastic_kernel::Deferred,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            let Some(g) = left.pop_front() else {
                let k = Arc::clone(&self.kernel);
                let reply = self.answered(applied);
                k.settle_deferred(
                    d.pid(),
                    fantastic_kernel::Outcome::of_reply(Some(d.pid()), reply),
                );
                return;
            };
            let k = Arc::clone(&self.kernel);
            let item = fantastic_kernel::Item::new(root.clone(), g.clone());
            k.call_then(item, move |out| async move {
                if let Some(e) = out.result.get("error").and_then(Value::as_str) {
                    let refused = json!({
                        "error": crate::PROBES.render("user_grant_refused", &[("e", e)]),
                        "reason": "unauthorized",
                        "grant": g,
                    });
                    self.kernel.settle_deferred(
                        d.pid(),
                        fantastic_kernel::Outcome::of_reply(Some(d.pid()), refused),
                    );
                    return;
                }
                self.grant(root, left, applied + 1, d).await;
            })
            .await;
        })
    }

    /// The grants applied: the proposal held, the inquiry counted, the answer sent
    /// later, and the reply.
    fn answered(self, applied: u64) -> Value {
        let Self {
            me,
            kernel,
            inquiries,
            proposals,
            a,
            answer,
            task,
            asker,
        } = self;
        if let Some(act) = &a.action {
            proposals.with(&me, |v| v.push(Value::Object(act.clone())));
        }
        let n = inquiries.with(&me, |n| {
            *n += 1;
            *n
        });
        // A PERSON READS, THEN REPLIES (fully async) — later, as this agent's own
        // call into the asker's conversation under the inquiry's pid, gated like any
        // call.
        let pid = task.map_or_else(|| "-".to_string(), |t| t.0.to_string());
        let text = crate::PROBES.render(
            "user_reply",
            &[
                ("pid", &pid),
                ("me", me.as_str()),
                (
                    "body",
                    &serde_json::json!({"answer": answer, "request_id": a.request_id.clone().unwrap_or_default()}).to_string(),
                ),
            ],
        );
        if let Some(asker) = asker {
            let k = Arc::clone(&kernel);
            let reply_client = a.reply_client_id.clone();
            kernel.spawn_task(&me, "inquiry_answer", async move {
                tokio::time::sleep(READ_DELAY).await;
                let item = fantastic_kernel::Item::new(
                    asker,
                    json!({"type": "send", "text": text, "client_id": reply_client}),
                );
                // a call: the asker's accept settles it, nothing waits for that
                k.call_then(item, |_| async {}).await;
            });
        }
        // `granted` is the count of grants actually APPLIED — the sender needs to
        // know the door opened, not just that a human replied.
        json!({"accepted": true, "re": task.map_or(Value::Null, |t| json!(t.0)), "request_id": a.request_id, "inquiries": n, "granted": applied})
    }
}

// ─────────────────────────────────────────────────────────────────
// ORACLE — a fixed body of knowledge that answers QUESTIONS.
// ─────────────────────────────────────────────────────────────────

/// An ORACLE — a fixed body of knowledge that answers QUESTIONS,
/// deterministically.
///
/// One of the pieces of the multi-agent test: each solver has its own oracle,
/// and the oracle knows only its own ledger. It is NOT a model (no lane, exact,
/// cheap): `ask` is keyword search over the ledger lines on the record — every
/// word of 3+ letters in the question is matched case-insensitively, the lines
/// that hit the MOST keywords come back, at most `limit` of them. So a precise
/// question ("which room is Dana in") answers, and "tell me everything" returns
/// noise, which is the point: the solver must work out what to ask.
///
/// Knowledge is POLICY ON THE RECORD (`lines`), written by the fixture; the
/// bundle holds nothing. `asked` on reflect is the tally the scorer reads — a
/// solver that only TALKS about its oracle leaves it at zero.
#[derive(Default)]
pub struct OracleProbe {
    /// How many questions this oracle really answered, PER AGENT ID. THE SCORE.
    /// A solver's own oracle keeps its own tally,
    /// and a scenario with several oracles must not pool them.
    asked: PerAgent<u64>,
}

pub const ORACLE_MODULE: &str = "oracle_probe.tools";

fn oracle_sentence() -> &'static str {
    crate::PROBES.text("oracle_sentence")
}

/// Every `[A-Za-z0-9_]{3,}` run in `q`, lowercased.
/// No regex crate: a hand scan.
fn keywords(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in q.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            cur.push(c);
        } else {
            if cur.chars().count() >= 3 {
                let w = cur.to_lowercase();
                if !out.contains(&w) {
                    out.push(w);
                }
            }
            cur.clear();
        }
    }
    if cur.chars().count() >= 3 {
        let w = cur.to_lowercase();
        if !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

#[async_trait]
impl Handler for OracleProbe {
    type Call = verbs::oracle::Call;

    fn name(&self) -> &str {
        "oracle_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("oracle_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::oracle::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::oracle::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::oracle::Call;
        let reply = match call {
            Call::Reflect(_) => json!({
                "id": agent_id.as_str(),
                "sentence": oracle_sentence(),
                "asked": self.asked.get(agent_id),
            }),
            Call::Ask(a) => {
                let q = a.question;
                {
                    let lines: Vec<String> = kernel
                        .resolve_target(agent_id.as_str())
                        .and_then(|ag| ag.record().meta.get("lines").cloned())
                        .and_then(|v| v.as_array().cloned())
                        // Every ledger line renders as plain text,
                        // so a number, a bool or a dict on the record reads as
                        // its plain text — not as JSON.
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    if lines.is_empty() {
                        // NO DEFAULT. An unwired oracle says so rather than
                        // inventing knowledge it was never given.
                        json!({
                            "error": crate::PROBES.text("oracle_no_lines"),
                            "reason": "not_connected",
                        })
                    } else {
                        self.asked.with(agent_id, |n| *n += 1);
                        let limit = a.limit as usize;
                        let words = keywords(&q);
                        let mut scored: Vec<(usize, String)> = lines
                            .into_iter()
                            .filter_map(|ln| {
                                let low = ln.to_lowercase();
                                let hits = words.iter().filter(|w| low.contains(*w)).count();
                                (hits > 0).then_some((hits, ln))
                            })
                            .collect();
                        // MOST HITS FIRST, then by the line itself, so the same ledger
                        // answers the same question the same way every time.
                        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                        let matched = scored.len();
                        json!({
                            "answers": scored.into_iter().take(limit)
                                .map(|(_, ln)| ln).collect::<Vec<_>>(),
                            "matched": matched,
                        })
                    }
                }
            }
        };
        Ok(Some(reply))
    }
}

// ── slow ────────────────────────────────────────────────────────────────────

/// `slow` — work that is still IN FLIGHT when something else happens (a kernel
/// stop, a caller's timeout, a reboot of the AI that called it), work that FAILS,
/// work that just runs, and work that takes a stated time. `sleep` is the slow
/// verb the parity AI paths time out on.
///
/// The state is module-wide, so the
/// tallies here are the bundle's, not per agent.
#[derive(Default)]
pub struct SlowProbe {
    started: Counter,
    runs: Counter,
}

pub const SLOW_MODULE: &str = "slow_probe.tools";

#[async_trait]
impl Handler for SlowProbe {
    type Call = verbs::slow::Call;

    fn name(&self) -> &str {
        "slow_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("slow_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::slow::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::slow::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::slow::Call;
        let reply = match call {
            Call::Reflect(_) => json!({
                "id": agent_id.as_str(),
                "sentence": crate::PROBES.text("slow_sentence"),
            }),
            Call::Slow(_) => {
                self.started.bump();
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                json!({"finished": true})
            }
            Call::Work(_) => json!({"runs": self.runs.bump()}),
            Call::Fail(_) => return Err(raised("RuntimeError", crate::PROBES.text("slow_failed"))),
            Call::Started(_) => json!({"started": self.started.get()}),
            Call::Sleep(a) => {
                tokio::time::sleep(std::time::Duration::from_secs_f64(
                    a.seconds.as_f64().expect("a JSON number is a float"),
                ))
                .await;
                json!({"slept": a.seconds})
            }
        };
        Ok(Some(reply))
    }
}

#[cfg(test)]
mod tests;

// ── the vault (`docs_mechanics`) ────────────────────────────────────────────

/// A VAULT — opens only with a code its DETAILED docs teach. The `open` verb's
/// oneliner names its argument (`code:str`); only the detailed docs say how the
/// code is made from the vault's `serial` (shown on its reflect). Policy is ON
/// THE RECORD (`serial`, `secret`); `opened` is the tally the scorer reads.
#[derive(Default)]
pub struct VaultProbe {
    /// Successful opens, PER AGENT ID. THE SCORE.
    opened: PerAgent<u64>,
}

pub const VAULT_MODULE: &str = "vault_probe.tools";

fn vault_sentence() -> &'static str {
    crate::PROBES.text("vault_sentence")
}

#[async_trait]
impl Handler for VaultProbe {
    type Call = verbs::vault::Call;

    fn name(&self) -> &str {
        "vault_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("vault_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::vault::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::vault::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::vault::Call;
        let meta = kernel
            .resolve_target(agent_id.as_str())
            .map(|a| a.record().meta)
            .unwrap_or_default();
        let reply = match call {
            Call::Reflect(_) => json!({
                "id": agent_id.as_str(),
                "sentence": vault_sentence(),
                "serial": meta.get("serial").cloned().unwrap_or(Value::Null),
                "opened": self.opened.get(agent_id),
            }),
            Call::Open(a) => {
                let serial = meta
                    .get("serial")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let want = format!("V-{}", serial.chars().rev().collect::<String>());
                if a.code.trim() == want {
                    self.opened.with(agent_id, |n| *n += 1);
                    json!({"secret": meta.get("secret").cloned().unwrap_or(Value::Null)})
                } else {
                    json!({
                        "error": crate::PROBES.text("vault_wrong_code"),
                        "reason": "bad_arg", "arg": "code",
                    })
                }
            }
            Call::Count(_) => json!({"opened": self.opened.get(agent_id)}),
        };
        Ok(Some(reply))
    }
}

// ── the workshop (`long_task`) ──────────────────────────────────────────────

/// One order as far as it is built.
#[derive(Clone, Default)]
struct Order {
    /// The ticket of each fitted part, in order.
    tickets: Vec<String>,
    /// The mark of each fitted part, in order; told by its `check`.
    marks: Vec<String>,
    receipt: Option<String>,
    /// THE SCORE: every call, refused ones too.
    calls: Vec<Value>,
}

/// A WORKSHOP: work of many steps that hang on each other. A part goes on with the ticket the
/// part before it gave, and the order ships with the marks of every check, so no step can be
/// guessed or left out. The record says how long a check takes: at once, or so long that its
/// answer comes after later steps have been asked for.
#[derive(Default)]
pub struct WorkshopProbe {
    orders: PerAgent<Order>,
}

pub const WORKSHOP_MODULE: &str = "workshop_probe.tools";

/// A refusal of `verb`'s argument `arg`: the text `key`, naming `part`.
fn refused(key: &str, arg: &str, part: &str) -> Value {
    json!({
        "error": crate::PROBES.text(key).replace("{part}", part),
        "reason": "bad_arg", "arg": arg,
    })
}

impl Order {
    fn fit(&mut self, parts: &[String], part: &str, ticket: &str) -> Value {
        let Some(next) = parts.get(self.tickets.len()) else {
            return refused("workshop_all_fitted", "part", part);
        };
        if next != part {
            return refused("workshop_wrong_part", "part", next);
        }
        if self.tickets.last().map_or("open", String::as_str) != ticket {
            return refused("workshop_wrong_ticket", "ticket", part);
        }
        let ticket = format!("T-{part}-{}", token_hex(3));
        self.tickets.push(ticket.clone());
        self.marks.push(format!("M-{part}-{}", token_hex(3)));
        json!({"part": part, "ticket": ticket, "left": parts.len() - self.tickets.len()})
    }

    fn check(&self, at: Option<usize>, part: &str) -> Value {
        match at.and_then(|i| self.marks.get(i)) {
            Some(mark) => json!({"part": part, "mark": mark}),
            None => refused("workshop_not_fitted", "part", part),
        }
    }

    fn ship(&mut self, parts: &[String], marks: &[String]) -> Value {
        if self.receipt.is_some() {
            return refused("workshop_shipped", "marks", "");
        }
        if self.marks.len() < parts.len() || self.marks != marks {
            return refused("workshop_wrong_marks", "marks", "");
        }
        let receipt = format!("R-{}", token_hex(4));
        self.receipt = Some(receipt.clone());
        json!({"receipt": receipt})
    }

    /// `reply`, noted as a call of `verb`.
    fn noted(&mut self, verb: &str, part: &str, reply: Value) -> Value {
        let ok = reply.get("error").is_none();
        self.calls
            .push(json!({"verb": verb, "part": part, "ok": ok}));
        reply
    }
}

#[async_trait]
impl Handler for WorkshopProbe {
    type Call = verbs::workshop::Call;

    fn name(&self) -> &str {
        "workshop_probe"
    }

    fn man(&self) -> &'static str {
        crate::PROBES.text("workshop_man")
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::workshop::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::workshop::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::workshop::Call;
        let meta = kernel
            .resolve_target(agent_id.as_str())
            .map(|a| a.record().meta)
            .unwrap_or_default();
        let parts: Vec<String> = meta
            .get("parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(str::to_string))
            .collect();
        let order = |f: &mut dyn FnMut(&mut Order) -> Value| self.orders.with(agent_id, f);
        let reply = match call {
            Call::Reflect(_) => json!({
                "id": agent_id.as_str(),
                "sentence": crate::PROBES.text("workshop_sentence"),
                "parts": parts,
            }),
            Call::Fit(a) => order(&mut |o| {
                let r = o.fit(&parts, &a.part, &a.ticket);
                o.noted("fit", &a.part, r)
            }),
            Call::Check(a) => {
                let at = parts.iter().position(|p| *p == a.part);
                let reply = order(&mut |o| {
                    let r = o.check(at, &a.part);
                    o.noted("check", &a.part, r)
                });
                let takes = meta
                    .get("check_seconds")
                    .and_then(|s| s.get(at?))
                    .and_then(Value::as_f64);
                if let Some(s) = takes.filter(|s| *s > 0.0 && reply.get("error").is_none()) {
                    tokio::time::sleep(std::time::Duration::from_secs_f64(s)).await;
                }
                reply
            }
            Call::Ship(a) => order(&mut |o| {
                let r = o.ship(&parts, &a.marks);
                o.noted("ship", "", r)
            }),
            Call::Calls(_) => {
                let o = self.orders.get(agent_id);
                json!({"calls": o.calls, "receipt": o.receipt})
            }
        };
        Ok(Some(reply))
    }
}

/// The descriptions of `dispenser_probe`'s verb and record schemas, by key (#760).
/// This crate's probe texts, by key (#760).
pub(crate) static PROBES: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/probes.txt"));

pub(crate) static DISPENSER_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/dispenser.txt"));
/// The descriptions of `oracle_probe`'s verb and record schemas, by key (#760).
pub(crate) static ORACLE_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/oracle.txt"));
/// The descriptions of `plant_probe`'s verb and record schemas, by key (#760).
pub(crate) static PLANT_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/plant.txt"));
/// The descriptions of `purchase_probe`'s verb and record schemas, by key (#760).
pub(crate) static PURCHASE_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/purchase.txt"));
/// The descriptions of `slow_probe`'s verb and record schemas, by key (#760).
pub(crate) static SLOW_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/slow.txt"));
/// The descriptions of `user_probe`'s verb and record schemas, by key (#760).
pub(crate) static USER_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/user.txt"));
/// The descriptions of `vault_probe`'s verb and record schemas, by key (#760).
pub(crate) static VAULT_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/vault.txt"));
/// The descriptions of `workshop_probe`'s verb and record schemas, by key (#760).
pub(crate) static WORKSHOP_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/workshop.txt"));
