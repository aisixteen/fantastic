//! WHAT EACH AGENT RUNS (#1290): the exec jobs and monitors an agent started, read from the
//! holders, never kept by the shell. Each exec agent's `status` and `monitors` rows name their
//! `starter` (the agent whose call started the job or filed the monitor; null for the operator),
//! so a chat's row and its header show its own count, and its list says what each one is.
//!
//! A holder is read as a whole (its `status`, then its `monitors`) and its answer replaces what
//! the shell held of it; a live job's full row (`status {job_id}`: its command and last output
//! line) comes after it, one read per job. A PTY job is a terminal, not counted; an ended job and
//! a dead monitor leave.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use fantastic_host::model::AgentId;

/// The bundle of the agents that hold jobs and monitors.
pub const HOLDER: &str = "exec_bridge.tools";

/// The holders' rows as last read.
#[derive(Debug, Default)]
pub struct Held {
    /// Each holder's `status` and `monitors` replies.
    of: BTreeMap<AgentId, (Value, Value)>,
    /// A live job's full row, by its holder and id.
    rows: HashMap<(AgentId, i64), Value>,
}

/// A job an agent runs, as its list line says it.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub holder: AgentId,
    pub id: i64,
    pub status: String,
    pub started_at: Option<f64>,
    pub command: String,
    pub last_line: String,
}

/// A monitor an agent runs, as its list line says it.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub holder: AgentId,
    pub id: i64,
    pub job_id: i64,
    pub pattern: Option<String>,
    pub label: Option<String>,
}

fn live(j: &Value) -> bool {
    matches!(j["status"].as_str(), Some("running" | "stopping")) && j["pty"] != Value::Bool(true)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How long a job has run, `secs` seconds: "42s", "3m", "1h 5m", "2d".
pub fn run_text(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86400 {
        let m = (s % 3600) / 60;
        if m == 0 {
            format!("{}h", s / 3600)
        } else {
            format!("{}h {m}m", s / 3600)
        }
    } else {
        format!("{}d", s / 86400)
    }
}

/// The count of `jobs` jobs and `monitors` monitors: "1 job", "2 jobs · 1 monitor"; "" for none.
pub fn count_text(jobs: usize, monitors: usize) -> String {
    let mut out = Vec::new();
    if jobs > 0 {
        out.push(format!("{jobs} job{}", if jobs == 1 { "" } else { "s" }));
    }
    if monitors > 0 {
        out.push(format!(
            "{monitors} monitor{}",
            if monitors == 1 { "" } else { "s" }
        ));
    }
    out.join(" · ")
}

impl Held {
    /// Holder `holder` read: its `status` and `monitors` replies (a refusal or no job table holds
    /// nothing). Its job rows that are not live any more go.
    pub fn set(&mut self, holder: &str, status: Value, monitors: Value) {
        let live_ids: Vec<i64> = Self::jobs_in(&status)
            .filter(|j| live(j))
            .filter_map(|j| j["job_id"].as_i64())
            .collect();
        self.rows
            .retain(|(h, id), _| h != holder || live_ids.contains(id));
        self.of.insert(holder.to_string(), (status, monitors));
    }

    /// A live job's full row (`status {job_id}`), read after its holder.
    pub fn set_row(&mut self, holder: &str, job_id: i64, row: Value) {
        if row["job_id"].as_i64() == Some(job_id) {
            self.rows.insert((holder.to_string(), job_id), row);
        }
    }

    /// The holders that are not in `now` any more are forgotten.
    pub fn keep(&mut self, now: &[AgentId]) {
        self.of.retain(|h, _| now.contains(h));
        self.rows.retain(|(h, _), _| now.contains(h));
    }

    fn jobs_in(status: &Value) -> impl Iterator<Item = &Value> {
        status["jobs"].as_array().into_iter().flatten()
    }

    /// The live jobs of a holder's `status` reply that an agent started: (job id, starter).
    pub fn started(status: &Value) -> Vec<(i64, String)> {
        Self::jobs_in(status)
            .filter(|j| live(j))
            .filter_map(|j| Some((j["job_id"].as_i64()?, j["starter"].as_str()?.to_string())))
            .collect()
    }

    /// The live pipe jobs `agent` started, holder by holder, oldest first.
    pub fn jobs_of(&self, agent: &str) -> Vec<Job> {
        let mut out = Vec::new();
        for (holder, (status, _)) in &self.of {
            for j in Self::jobs_in(status) {
                if !live(j) || j["starter"].as_str() != Some(agent) {
                    continue;
                }
                let Some(id) = j["job_id"].as_i64() else {
                    continue;
                };
                let full = self.rows.get(&(holder.clone(), id)).unwrap_or(j);
                let mut command: Vec<String> = full["command"]
                    .as_str()
                    .map(str::to_string)
                    .into_iter()
                    .collect();
                command.extend(
                    full["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a.as_str().map(str::to_string)),
                );
                out.push(Job {
                    holder: holder.clone(),
                    id,
                    status: j["status"].as_str().unwrap_or("").to_string(),
                    started_at: j["started_at"].as_f64(),
                    command: command.join(" "),
                    last_line: one_line(full["last_line"].as_str().unwrap_or("")),
                });
            }
        }
        out
    }

    /// The running monitors `agent` filed, holder by holder.
    pub fn monitors_of(&self, agent: &str) -> Vec<Monitor> {
        let mut out = Vec::new();
        for (holder, (_, mons)) in &self.of {
            for m in mons["monitors"].as_array().into_iter().flatten() {
                if m["status"].as_str() != Some("running") || m["starter"].as_str() != Some(agent) {
                    continue;
                }
                let (Some(id), Some(job_id)) = (m["monitor_id"].as_i64(), m["job_id"].as_i64())
                else {
                    continue;
                };
                out.push(Monitor {
                    holder: holder.clone(),
                    id,
                    job_id,
                    pattern: m["match"].as_str().map(str::to_string),
                    label: m["label"].as_str().map(str::to_string),
                });
            }
        }
        out
    }

    /// `agent`'s count: "1 job · 1 monitor"; "" when it runs none.
    pub fn count(&self, agent: &str) -> String {
        count_text(self.jobs_of(agent).len(), self.monitors_of(agent).len())
    }

    /// `agent`'s list at `now` (epoch seconds): one line per job ("job 7 on shell · cargo build
    /// · 3m · running · Compiling foo") and per monitor ("monitor 3 on shell · job 7 · match
    /// 'ERROR' · build").
    pub fn lines(&self, agent: &str, now: f64) -> Vec<String> {
        let mut out = Vec::new();
        for j in self.jobs_of(agent) {
            let mut parts = vec![format!("job {} on {}", j.id, j.holder)];
            if !j.command.is_empty() {
                parts.push(j.command);
            }
            if let Some(t) = j.started_at {
                parts.push(run_text(now - t));
            }
            parts.push(j.status);
            if !j.last_line.is_empty() {
                parts.push(j.last_line);
            }
            out.push(parts.join(" · "));
        }
        for m in self.monitors_of(agent) {
            let mut parts = vec![
                format!("monitor {} on {}", m.id, m.holder),
                format!("job {}", m.job_id),
            ];
            parts.push(match m.pattern {
                Some(p) if !p.is_empty() => format!("match '{p}'"),
                _ => "every line".to_string(),
            });
            if let Some(l) = m.label.filter(|l| !l.is_empty()) {
                parts.push(l);
            }
            out.push(parts.join(" · "));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn holder() -> Held {
        let mut h = Held::default();
        h.set(
            "shell",
            json!({"jobs": [
                {"job_id": 7, "status": "running", "started_at": 100.0, "starter": "lead", "pty": false},
                {"job_id": 8, "status": "running", "started_at": 100.0, "starter": "other", "pty": false},
                {"job_id": 9, "status": "done", "started_at": 100.0, "starter": "lead", "pty": false},
                {"job_id": 10, "status": "running", "started_at": 100.0, "starter": "lead", "pty": true},
                {"job_id": 11, "status": "running", "started_at": 100.0, "starter": null, "pty": false}
            ]}),
            json!({"monitors": [
                {"monitor_id": 3, "job_id": 7, "starter": "lead", "match": "ERROR", "label": "build", "status": "running"},
                {"monitor_id": 4, "job_id": 7, "starter": "lead", "match": null, "status": "dead"},
                {"monitor_id": 5, "job_id": 8, "starter": "other", "match": null, "status": "running"}
            ]}),
        );
        h
    }

    #[test]
    fn an_agent_counts_its_own_live_pipe_jobs_and_running_monitors() {
        let h = holder();
        assert_eq!(h.count("lead"), "1 job · 1 monitor");
        assert_eq!(h.count("other"), "1 job · 1 monitor");
        assert_eq!(h.count("nobody"), "");
        assert_eq!(count_text(2, 0), "2 jobs");
        assert_eq!(count_text(0, 3), "3 monitors");
        assert_eq!(
            Held::started(&h.of["shell"].0),
            vec![(7, "lead".to_string()), (8, "other".to_string())],
            "the live jobs an agent started: the full rows to read"
        );
    }

    #[test]
    fn its_list_says_what_each_one_is_with_the_full_row_where_read() {
        let mut h = holder();
        assert_eq!(
            h.lines("lead", 280.0),
            vec![
                "job 7 on shell · 3m · running",
                "monitor 3 on shell · job 7 · match 'ERROR' · build"
            ]
        );
        h.set_row("shell", 7, json!({"job_id": 7, "command": "cargo", "args": ["build"], "last_line": "  Compiling\tfoo "}));
        assert_eq!(
            h.lines("lead", 280.0)[0],
            "job 7 on shell · cargo build · 3m · running · Compiling foo"
        );
        assert_eq!(run_text(42.0), "42s");
        assert_eq!(run_text(3900.0), "1h 5m");
        assert_eq!(run_text(7200.0), "2h");
        assert_eq!(run_text(200000.0), "2d");
    }

    #[test]
    fn a_holder_read_again_replaces_what_was_held_and_a_holder_gone_is_forgotten() {
        let mut h = holder();
        h.set_row("shell", 7, json!({"job_id": 7, "command": "sleep"}));
        h.set(
            "shell",
            json!({"jobs": [{"job_id": 7, "status": "done", "starter": "lead"}]}),
            json!({"monitors": []}),
        );
        assert_eq!(
            h.count("lead"),
            "",
            "the job ended, and its monitor with it"
        );
        assert!(h.rows.is_empty(), "an ended job's row goes");
        h.set("shell", json!({"error": "refused"}), json!(null));
        assert_eq!(h.count("lead"), "");
        let mut h = holder();
        h.keep(&[]);
        assert_eq!(h.count("lead"), "", "a holder no longer in the tree");
    }
}
