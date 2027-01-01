//! MONITORS — a filter on a running job's OUTPUT that tells an
//! agent when something it watches for appears: how a long run is stopped EARLY.
//!
//! A job's output already flows through this bridge line by line, so a monitor POLLS
//! NOTHING: each line is matched as it arrives (`match`, a regex in a backtracking
//! dialect, searched; absent = every line), and a match is SENT to `notify` as a message.
//! `every` throttles delivery — the first match goes at once, later ones are gathered
//! and delivered at most once per `every` seconds — and a timer exists only while
//! something waits. An idle monitor wakes never. `tail` caps the lines in one
//! delivery to the newest N.
//!
//! Each delivery is a call made by this bridge AS ITSELF (it must hold a line on
//! `notify`, or reach it by position), fire-and-forget as its own
//! task. A monitor IS a kernel task (its id is the `monitor_id`): `ps` lists it, kernel
//! `cancel` (or `unmonitor`) ends it, and it ends with its job: ONE last delivery,
//! headed `job ended`, carries what still waited (the header alone when nothing did).
//! The end is marked on the job row before its monitors are told, and `monitor` checks
//! that mark and files the monitor under the one monitors lock, so no monitor is ever
//! filed after its job's end went out. RAM only, like the job it watches.
//!
//! A DELIVERY THE TARGET REFUSES (the call gate: `unauthorized`, `not_allowed`;
//! no such agent: `unknown_agent`; no such verb: `unhandled`) ENDS the monitor — never a silent drop. The refusal is LOUD
//! three ways: a warning line naming monitor, job, target and
//! refusal; a `monitor_dead` event on this bridge's inbox (its watchers see it); and
//! the dead monitor stays in `monitors` with `status: "dead"` and the refusal as
//! `error` until `unmonitor` clears it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use fancy_regex::Regex;
use fantastic_bundle::py_repr_value;
use fantastic_kernel::refusal::{bad, refusal, with, NOT_FOUND};
use fantastic_kernel::{AgentId, Item, Kernel, TaskId};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::JobRef;

enum Msg {
    Line(String),
    End,
    /// The target refused a delivery: stop now, deliver nothing more.
    Dead,
}

/// What a refused delivery answers — the target will never take one.
const REFUSED: [&str; 4] = [
    fantastic_kernel::refusal::UNAUTHORIZED,
    fantastic_kernel::refusal::UNKNOWN_AGENT,
    fantastic_kernel::refusal::NOT_ALLOWED,
    fantastic_kernel::refusal::UNHANDLED,
];

struct Mon {
    owner: AgentId,
    job_id: TaskId,
    notify: String,
    pattern: Option<String>,
    matcher: Option<Regex>,
    /// As the caller wrote it (an int stays an int), echoed by `monitor`/`monitors`.
    every: Value,
    tail: u64,
    label: Option<String>,
    tx: mpsc::UnboundedSender<Msg>,
    carry: String,
    delivered: u64,
    pending: usize,
    /// Set when `notify` refused a delivery: the monitor is dead.
    error: Option<String>,
}

/// What the monitor's task needs, fixed at its start.
struct Cfg {
    owner: AgentId,
    job_id: TaskId,
    notify: String,
    every: Option<f64>,
    tail: usize,
    label: Option<String>,
    caller: Option<String>,
    call: Option<i64>,
}

/// Keyed by (owner, monitor id): a monitor id is a task id of its kernel.
type Key = (String, i64);

/// The monitors of one kernel.
#[derive(Default)]
pub struct Monitors(Mutex<BTreeMap<Key, Mon>>);

impl Monitors {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<Key, Mon>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The monitors kept on `kernel`.
fn monitors(kernel: &Kernel) -> Arc<Monitors> {
    kernel.extension::<Monitors>("exec.monitors")
}

fn matches(m: &Mon, line: &str) -> bool {
    m.matcher
        .as_ref()
        .is_none_or(|r| r.is_match(line).unwrap_or(false))
}

/// One output line of the job: queued for every monitor whose `match` it meets.
pub fn feed_line(kernel: &Kernel, owner: &AgentId, job_id: TaskId, line: &str) {
    let table = monitors(kernel);
    for m in table.lock().values() {
        if &m.owner == owner && m.job_id == job_id && m.error.is_none() && matches(m, line) {
            let _ = m.tx.send(Msg::Line(line.to_string()));
        }
    }
}

/// A PTY chunk: split into lines (a partial line waits for its end).
pub fn feed_text(kernel: &Kernel, owner: &AgentId, job_id: TaskId, text: &str) {
    let table = monitors(kernel);
    for m in table.lock().values_mut() {
        if &m.owner != owner || m.job_id != job_id || m.error.is_some() {
            continue;
        }
        let buf = std::mem::take(&mut m.carry) + text;
        let mut parts: Vec<&str> = buf.split('\n').collect();
        m.carry = parts.pop().unwrap_or_default().to_string();
        for line in parts {
            let line = line.trim_end_matches('\r');
            if matches(m, line) {
                let _ = m.tx.send(Msg::Line(line.to_string()));
            }
        }
    }
}

/// The job is gone: marked so (`monitor` refuses it from here on), then each of its
/// monitors delivers what waits, then ends.
pub fn job_ended(kernel: &Kernel, owner: &AgentId, job_id: TaskId) {
    if let Some(j) = crate::jobs::jobs(kernel)
        .lock()
        .get_mut(&(owner.clone(), job_id))
    {
        j.monitors_closed = true;
    }
    let table = monitors(kernel);
    for m in table.lock().values_mut() {
        if &m.owner != owner || m.job_id != job_id || m.error.is_some() {
            continue;
        }
        let carry = std::mem::take(&mut m.carry);
        let line = carry.trim_end_matches('\r');
        if !carry.is_empty() && matches(m, line) {
            let _ = m.tx.send(Msg::Line(line.to_string()));
        }
        let _ = m.tx.send(Msg::End);
    }
}

/// The monitor's END GUARD, held by its task's future FROM ITS FORK, as a job's pump
/// holds [`crate::jobs::Ready`]: on every way out of the task, a cancel that lands before
/// the task first ran included (its body is then dropped unpolled), the monitor leaves
/// the table. A guard made in the task's body is never made when the body never runs,
/// and the monitor stayed listed as running with no task behind it.
///
/// The id is the task's own, known only after the fork, so `monitor` and this guard
/// meet either way round: the guard says it went before it looks for the id, `monitor`
/// files the id before it looks whether the guard went, and whichever comes second
/// removes the row. The guard takes the table's lock only once the id is filed:
/// `monitor` holds that lock across the fork.
struct RemoveOnDrop {
    owner: String,
    id: Arc<OnceLock<i64>>,
    went: Arc<AtomicBool>,
    table: Arc<Monitors>,
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        self.went.store(true, Ordering::SeqCst);
        let Some(&id) = self.id.get() else {
            return;
        };
        let key = (self.owner.clone(), id);
        let mut g = self.table.lock();
        // a DEAD monitor stays listed (its `error` says why) until `unmonitor`
        if g.get(&key).is_some_and(|m| m.error.is_none()) {
            g.remove(&key);
        }
    }
}

fn header(cfg: &Cfg, id: i64, ended: bool) -> String {
    let who = if cfg.caller.as_deref() == Some(cfg.notify.as_str()) {
        "your".to_string()
    } else {
        format!(
            "{}'s",
            cfg.caller
                .as_deref()
                .unwrap_or_else(|| crate::REFUSALS.text("the_operator"))
        )
    };
    let call = cfg
        .call
        .map_or_else(|| "None".to_string(), |c| c.to_string());
    let mut parts = vec![
        format!("monitor {id}"),
        format!("job {}", cfg.job_id.get()),
        format!("from {who} call {call}"),
    ];
    if let Some(l) = &cfg.label {
        parts.push(format!("\"{l}\""));
    }
    if ended {
        parts.push(crate::REFUSALS.text("job_ended").to_string());
    }
    format!("[{}]", parts.join(" · "))
}

fn set_pending(kernel: &Kernel, key: &Key, n: usize) {
    if let Some(m) = monitors(kernel).lock().get_mut(key) {
        m.pending = n;
    }
}

/// The monitor's task: gather what matched, deliver it on the throttle, end with the
/// job or a cancel. No timer while nothing waits.
async fn run(
    cfg: Cfg,
    gone: RemoveOnDrop,
    id_rx: oneshot::Receiver<TaskId>,
    mut rx: mpsc::UnboundedReceiver<Msg>,
    kernel: Arc<Kernel>,
) {
    let _gone = gone;
    let Ok(id) = id_rx.await else { return };
    let id = id.get();
    let key: Key = (cfg.owner.0.clone(), id);
    let mut last: Option<Instant> = None;
    let mut pending = Gathered::new(cfg.tail);
    let mut ended = false;
    let window_open = |last: Option<Instant>| {
        cfg.every
            .is_none_or(|e| last.is_none_or(|l| l.elapsed().as_secs_f64() >= e))
    };
    loop {
        if pending.is_empty() || !window_open(last) {
            let got = if pending.is_empty() {
                rx.recv().await.map(Some)
            } else {
                let left =
                    cfg.every.unwrap_or(0.0) - last.map_or(0.0, |l| l.elapsed().as_secs_f64());
                match tokio::time::timeout(Duration::from_secs_f64(left.max(0.0)), rx.recv()).await
                {
                    Ok(m) => m.map(Some),
                    Err(_) => Some(None),
                }
            };
            match got {
                None => ended = true,
                Some(None) => {}
                Some(Some(first)) => {
                    let mut dead = false;
                    let mut take = |m: Msg| match m {
                        Msg::Line(l) => pending.take(l),
                        Msg::End => ended = true,
                        Msg::Dead => dead = true,
                    };
                    take(first);
                    while let Ok(m) = rx.try_recv() {
                        take(m);
                    }
                    if dead {
                        return;
                    }
                }
            }
            set_pending(&kernel, &key, pending.matched);
        }
        // the job's end is ALWAYS delivered, even with nothing left waiting
        if ended || (!pending.is_empty() && window_open(last)) {
            let gathered = std::mem::replace(&mut pending, Gathered::new(cfg.tail));
            deliver(&cfg, &key, gathered, ended, &kernel);
            last = Some(Instant::now());
            set_pending(&kernel, &key, 0);
        }
        if ended {
            return;
        }
    }
}

/// What a monitor gathered since its last delivery: how many lines matched, and the
/// newest `tail` of them. A delivery carries no more than those, so the others are
/// counted and not kept: a job that prints fast in a long window fills no memory.
struct Gathered {
    tail: usize,
    matched: usize,
    lines: std::collections::VecDeque<String>,
}

impl Gathered {
    fn new(tail: usize) -> Self {
        Self {
            tail,
            matched: 0,
            lines: std::collections::VecDeque::new(),
        }
    }

    fn take(&mut self, line: String) {
        self.matched += 1;
        self.lines.push_back(line);
        if self.lines.len() > self.tail {
            self.lines.pop_front();
        }
    }

    fn is_empty(&self) -> bool {
        self.matched == 0
    }

    /// A delivery's body: the newest lines, and how many older ones it leaves out.
    fn body(&self) -> String {
        let dropped = self.matched - self.lines.len();
        let mut body = Vec::from_iter(self.lines.iter().map(String::as_str)).join("\n");
        if dropped > 0 {
            body.push_str(
                &crate::REFUSALS.render("lines_dropped", &[("dropped", &dropped.to_string())]),
            );
        }
        body
    }
}

fn deliver(cfg: &Cfg, key: &Key, lines: Gathered, ended: bool, kernel: &Arc<Kernel>) {
    let id = key.1;
    let body = lines.body();
    match monitors(kernel).lock().get_mut(key) {
        // dead: the target refused an earlier delivery
        Some(m) if m.error.is_some() => return,
        Some(m) => m.delivered += 1,
        None => {}
    }
    let head = header(cfg, id, ended);
    let text = if lines.is_empty() {
        head
    } else {
        format!("{head}\n{body}")
    };
    let k = Arc::clone(kernel);
    let target = AgentId::from(cfg.notify.as_str());
    // the monitor's lines come from this exec agent: its id is their client
    let item = Item::new(
        target,
        json!({"type": "send", "text": text, "client_id": cfg.owner.as_str()}),
    );
    let key = key.clone();
    let (owner, job_id, notify) = (cfg.owner.clone(), cfg.job_id.get(), cfg.notify.clone());
    // THE DELIVERY IS A CALL (#795): acked at once; its settle comes back as a
    // message, and a refusal — at launch or in the settle — ends the monitor.
    kernel.spawn_task(&cfg.owner, "monitor_notify", async move {
        let judge = Judge {
            key,
            owner,
            id,
            job_id,
            notify,
            kernel: Arc::clone(&k),
        };
        let later = judge.clone();
        let ack = k
            .call(item, move |o| async move { later.judge(&o.result).await })
            .await;
        if ack.status != fantastic_kernel::Status::Accepted {
            judge.judge(&ack.result).await;
        }
    });
}

/// What judges one delivery's answer: a refusal kills the monitor, loudly.
#[derive(Clone)]
struct Judge {
    key: Key,
    owner: AgentId,
    id: i64,
    job_id: i64,
    notify: String,
    kernel: Arc<Kernel>,
}

impl Judge {
    async fn judge(&self, got: &Value) {
        let reason = got.get("reason").and_then(Value::as_str).unwrap_or("");
        if !REFUSED.contains(&reason) {
            return;
        }
        let why = {
            let table = monitors(&self.kernel);
            let mut g = table.lock();
            let Some(m) = g.get_mut(&self.key) else {
                return;
            };
            // each refused delivery is taken back, one that was out with an earlier one too
            m.delivered = m.delivered.saturating_sub(1);
            if m.error.is_some() {
                return;
            }
            let why = got
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or(reason)
                .to_string();
            m.error = Some(why.clone());
            let _ = m.tx.send(Msg::Dead);
            why
        };
        refused(
            &self.owner,
            self.id,
            self.job_id,
            &self.notify,
            reason,
            &why,
            &self.kernel,
        )
        .await;
    }
}

/// The monitor just died of a refused delivery: say so — a
/// stderr warning and a `monitor_dead` event on the bridge's inbox. The gate
/// decision stands; only the silence is removed.
async fn refused(
    owner: &AgentId,
    id: i64,
    job_id: i64,
    notify: &str,
    reason: &str,
    why: &str,
    kernel: &Arc<Kernel>,
) {
    log_line(crate::REFUSALS.render(
        "monitor_dead",
        &[
            ("owner", &owner.0.to_string()),
            ("id", &id.to_string()),
            ("job_id", &job_id.to_string()),
            ("notify", notify),
            ("why", why),
        ],
    ));
    kernel
        .emit(
            owner,
            json!({
                "type": "monitor_dead",
                "monitor_id": id,
                "job_id": job_id,
                "notify": notify,
                "reason": reason,
                "error": why,
            }),
        )
        .await;
}

/// Lines a test reads back instead of stderr — `None` sends them to stderr.
pub static LOG_SINK: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// One warning line: the BARE message on stderr, unless a test reads it back.
fn log_line(msg: String) {
    let mut g = LOG_SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match g.as_mut() {
        Some(buf) => buf.push(msg),
        None => fantastic_kernel::elog!("{msg}"),
    }
}

/// What a `monitor` call names: the job to watch, who to tell, the `match` regex
/// (every line when absent), the throttle, the lines one delivery carries and a label.
pub struct MonitorArgs {
    /// The job whose output is watched.
    pub job_id: i64,
    /// The agent each delivery is sent to.
    pub notify: String,
    /// The regex a line must match (searched), or every line.
    pub pattern: Option<String>,
    /// Seconds between deliveries, as the caller wrote the number.
    pub every: Option<serde_json::Number>,
    /// The newest N lines one delivery carries.
    pub tail: u64,
    /// A name shown in each delivery's head.
    pub label: Option<String>,
}

/// `monitor {job_id, notify, match?, every?, tail?, label?}`.
pub async fn monitor_reply(owner: &AgentId, a: &MonitorArgs, kernel: &Arc<Kernel>) -> Value {
    let jid = JobRef::of(a.job_id);
    {
        let jobs = crate::jobs::jobs(kernel);
        let g = jobs.lock();
        match jid.find(&g, owner) {
            None => return crate::no_such_job(&jid),
            Some(j) if !crate::jobs::alive(j) => {
                return bad("monitor", "job_id", crate::REFUSALS.text("running_job"))
            }
            Some(_) => {}
        }
    }
    let job_id = jid.id;
    let notify = a.notify.clone();
    // WHAT CAN NEVER ARRIVE IS REFUSED NOW (#1519): this agent sends each message itself, so one
    // it may not send to is no agent to notify, as a missing one is
    let told = kernel.resolve_target(notify.as_str());
    if !told.is_some_and(|t| kernel.may_call(owner, "send", &t.id)) {
        let mut r = refusal(
            NOT_FOUND,
            crate::REFUSALS.render(
                "no_agent_to_notify",
                &[("agent", &py_repr_value(&json!(notify)))],
            ),
        );
        with(&mut r, "arg", json!("notify"));
        return r;
    }
    let (pattern, matcher) = match &a.pattern {
        None => (None, None),
        Some(s) => match Regex::new(s) {
            Ok(r) => (Some(s.clone()), Some(r)),
            Err(e) => {
                return bad(
                    "monitor",
                    "match",
                    &crate::REFUSALS.render("valid_regex", &[("e", &e.to_string())]),
                )
            }
        },
    };
    let every = a.every.as_ref().and_then(serde_json::Number::as_f64);
    let tail = a.tail;
    let label = a.label.clone();
    let (tx, rx) = mpsc::unbounded_channel();
    let (id_tx, id_rx) = oneshot::channel();
    let cfg = Cfg {
        owner: owner.clone(),
        job_id,
        notify: notify.clone(),
        every,
        tail: tail as usize,
        label: label.clone(),
        caller: fantastic_kernel::send::current_origin().map(|a| a.0),
        call: fantastic_kernel::current_task().map(|t| t.get()),
    };
    // Checked again and filed under the ONE monitors lock `job_ended` fans out under:
    // a job whose end went out between the check above and here (its pump runs on
    // another worker) is refused, never handed a monitor that would never end.
    let monitor_table = monitors(kernel);
    let mut table = monitor_table.lock();
    {
        let jobs = crate::jobs::jobs(kernel);
        let g = jobs.lock();
        match g.get(&(owner.clone(), job_id)) {
            Some(j) if crate::jobs::alive(j) && !j.monitors_closed => {}
            _ => return bad("monitor", "job_id", crate::REFUSALS.text("running_job")),
        }
    }
    let gone = RemoveOnDrop {
        owner: owner.0.clone(),
        id: Arc::new(OnceLock::new()),
        went: Arc::new(AtomicBool::new(false)),
        table: Arc::clone(&monitor_table),
    };
    let (filed, went) = (Arc::clone(&gone.id), Arc::clone(&gone.went));
    let mid = kernel.spawn_task(
        owner,
        "monitor",
        run(cfg, gone, id_rx, rx, Arc::clone(kernel)),
    );
    let _ = filed.set(mid.get());
    table.insert(
        (owner.0.clone(), mid.get()),
        Mon {
            owner: owner.clone(),
            job_id,
            notify: notify.clone(),
            pattern: pattern.clone(),
            matcher,
            every: a.every.clone().map_or(Value::Null, Value::Number),
            tail,
            label: label.clone(),
            tx,
            carry: String::new(),
            delivered: 0,
            pending: 0,
            error: None,
        },
    );
    if went.load(Ordering::SeqCst) {
        // its task went before the id was filed: nothing is left to end it later
        table.remove(&(owner.0.clone(), mid.get()));
    }
    drop(table);
    let _ = id_tx.send(mid);
    json!({
        "monitor_id": mid.get(),
        "job_id": job_id.get(),
        "notify": notify,
        "match": pattern,
        "every": a.every.clone().map_or(Value::Null, Value::Number),
        "tail": tail,
        "label": label,
    })
}

/// `monitors` — this agent's monitors, a dead one with its `error`.
pub fn monitors_reply(kernel: &Kernel, owner: &AgentId) -> Value {
    let table = monitors(kernel);
    let list: Vec<Value> = table
        .lock()
        .iter()
        .filter(|(_, m)| &m.owner == owner)
        .map(|((_, id), m)| {
            json!({
                "monitor_id": id,
                "job_id": m.job_id.get(),
                "notify": m.notify,
                "match": m.pattern,
                "every": m.every.clone(),
                "tail": m.tail,
                "label": m.label,
                "delivered": m.delivered,
                "pending": m.pending,
                "status": if m.error.is_some() { "dead" } else { "running" },
                "error": m.error,
            })
        })
        .collect();
    json!({"monitors": list})
}

/// `unmonitor {monitor_id}` — end one of this agent's monitors.
pub async fn unmonitor_reply(owner: &AgentId, mid: i64, kernel: &Arc<Kernel>) -> Value {
    let key = (owner.0.clone(), mid);
    let dead = monitors(kernel).lock().get(&key).map(|m| m.error.is_some());
    if dead == Some(true) {
        // its task is over, only the record is left
        monitors(kernel).lock().remove(&key);
        return json!({"unmonitored": true, "monitor_id": mid});
    }
    if dead.is_none() {
        let mut r = refusal(
            NOT_FOUND,
            crate::REFUSALS.render("no_monitor", &[("mid", &mid.to_string())]),
        );
        with(&mut r, "monitor_id", json!(mid));
        return r;
    }
    kernel.cancel_task(&TaskId(mid)).await;
    json!({"unmonitored": true, "monitor_id": mid})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A job that prints a hundred thousand matching lines inside one window: the monitor
    /// keeps the newest `tail` of them, and its delivery says how many it leaves out.
    #[test]
    fn a_monitor_keeps_the_newest_tail_of_what_it_gathers_and_counts_the_rest() {
        let mut g = Gathered::new(3);
        assert!(g.is_empty());
        for n in 1..=100_000 {
            g.take(format!("line {n}"));
        }
        assert_eq!(g.lines.len(), 3);
        assert_eq!(g.matched, 100_000);
        let body = g.body();
        assert!(
            body.starts_with("line 99998\nline 99999\nline 100000"),
            "{body}"
        );
        assert!(body.contains("99997"), "{body}");
        // fewer lines than a delivery carries: all of them, and no count
        let mut g = Gathered::new(3);
        g.take("a".to_string());
        g.take("b".to_string());
        assert_eq!(g.body(), "a\nb");
    }
}
