//! WHAT A CHAT'S OWN CALLS RUN (#1290): the exec jobs and monitors a chat started, from its own
//! calls as its rows say them. The reply to a `start` or `run` it made names the job that runs
//! (`job_id`, while its `status` is running), the reply to a `monitor` the monitor it filed
//! (`monitor_id`, on its `job_id`), the reply to an `unmonitor` the monitor that ended; the job's
//! end message (`[exec job N ended]`, sent as the chat's own call) ends the job and the monitors
//! on it. Each id keeps the agent its call went to: the selected chat's list reads that agent's
//! own rows of them there (`status {job_id}`, `monitors`), and a row that says one ended takes it
//! off.
//!
//! The end message may stand on any line of a row that is no reply: a `late` row holds it under
//! its own first line (the job's chain had ended). A job the agent holds no more (`not_found`
//! naming it: a restart emptied its table) has ended too. A read answers only while nothing
//! changed what the chat runs since it was asked (`seq`): an older list lacks what was filed
//! after it.
//!
//! The rows are the ones the chat's view reads already (its `rows` block): a job older than them,
//! or a chat whose view never read them, is not known.

use std::collections::{BTreeMap, HashMap, HashSet};

use fantastic_ai::grammar::Grammar;
use fantastic_ai::route::header::{blocks, reply};
use fantastic_host::model::AgentId;
use fantastic_kernel::refusal::NOT_FOUND;
use serde_json::Value;

/// What each chat's own calls run, by chat.
#[derive(Debug, Default)]
pub struct Runs {
    of: HashMap<AgentId, Ran>,
}

/// One read where a chat's jobs and monitors run: on the agent its call went to, a job's own row
/// (`Some(job id)`: `status {job_id}`) or that agent's monitors (`None`: `monitors`).
pub type Read = (AgentId, Option<i64>);

/// What one chat's own calls run.
#[derive(Debug, Default)]
struct Ran {
    /// The rows reply walked last: its row count and its newest row's id.
    walked: Option<(usize, Option<i64>)>,
    /// Moved when what it runs changed and when its list is read: a read asked before answers
    /// nothing.
    asked: u64,
    /// Each running job, with the agent the call that started it went to.
    jobs: BTreeMap<i64, AgentId>,
    monitors: BTreeMap<i64, Mon>,
    /// The ids that ended: never counted again (a job's and a monitor's ids are the kernel's
    /// task ids, never the same).
    ended: HashSet<i64>,
    /// Each job's own row, as last read where it runs.
    job_rows: HashMap<i64, Value>,
}

/// A monitor a chat's call filed.
#[derive(Debug)]
struct Mon {
    /// The agent the call went to.
    on: AgentId,
    job: Option<i64>,
    /// What it watches: its row where read, else the reply that filed it.
    row: Value,
}

fn live(status: &Value) -> bool {
    matches!(status.as_str(), Some("running" | "stopping"))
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
        match (s % 3600) / 60 {
            0 => format!("{}h", s / 3600),
            m => format!("{}h {m}m", s / 3600),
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

/// A job's line on `on`, from its own row where read: "job 7 on shell · cargo build · 3m ·
/// running · Compiling foo"; "job 7 on shell · running" before its row is read.
fn job_line(on: &str, id: i64, row: Option<&Value>, now: f64) -> String {
    let mut parts = vec![format!("job {id} on {on}")];
    let Some(j) = row else {
        parts.push("running".to_string());
        return parts.join(" · ");
    };
    let command: Vec<&str> = j["command"]
        .as_str()
        .into_iter()
        .chain(
            j["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .filter(|s| !s.is_empty())
        .collect();
    if !command.is_empty() {
        parts.push(command.join(" "));
    }
    if let Some(t) = j["started_at"].as_f64() {
        parts.push(run_text(now - t));
    }
    parts.push(j["status"].as_str().unwrap_or("").to_string());
    let last = one_line(j["last_line"].as_str().unwrap_or(""));
    if !last.is_empty() {
        parts.push(last);
    }
    parts.join(" · ")
}

/// A monitor's line on `on`: what it watches, "monitor 9 on shell · job 7 · match 'ERROR' ·
/// build".
fn monitor_line(on: &str, id: i64, x: &Value) -> String {
    let mut parts = vec![
        format!("monitor {id} on {on}"),
        format!("job {}", x["job_id"]),
    ];
    parts.push(match x["match"].as_str() {
        Some(p) if !p.is_empty() => format!("match '{p}'"),
        _ => "every line".to_string(),
    });
    if let Some(l) = x["label"].as_str().filter(|l| !l.is_empty()) {
        parts.push(l.to_string());
    }
    parts.join(" · ")
}

impl Ran {
    /// Id `id` (a job's or a monitor's) ended: it is never counted again, nor is a monitor on a
    /// job that ended. True when it was counted.
    fn over(&mut self, id: i64) -> bool {
        let mut moved = self.jobs.remove(&id).is_some() | self.monitors.remove(&id).is_some();
        self.job_rows.remove(&id);
        self.ended.insert(id);
        let on_job: Vec<i64> = self
            .monitors
            .iter()
            .filter(|(_, m)| m.job == Some(id))
            .map(|(k, _)| *k)
            .collect();
        for k in on_job {
            self.monitors.remove(&k);
            self.ended.insert(k);
            moved = true;
        }
        moved
    }

    /// The chat's call of `verb` on `target` replied `v`.
    fn replied(&mut self, target: &str, verb: &str, v: &Value) -> bool {
        match verb {
            "start" | "run" => {
                let Some(id) = v["job_id"].as_i64() else {
                    return false;
                };
                if v["status"].as_str() != Some("running")
                    || self.ended.contains(&id)
                    || self.jobs.contains_key(&id)
                {
                    return false;
                }
                self.jobs.insert(id, target.to_string());
                true
            }
            "monitor" => {
                let Some(id) = v["monitor_id"].as_i64() else {
                    return false;
                };
                // a monitor on a job already ended is not counted
                if self.ended.contains(&id)
                    || self.monitors.contains_key(&id)
                    || v["job_id"]
                        .as_i64()
                        .is_some_and(|j| self.ended.contains(&j))
                {
                    return false;
                }
                let mon = Mon {
                    on: target.to_string(),
                    job: v["job_id"].as_i64(),
                    row: v.clone(),
                };
                self.monitors.insert(id, mon);
                true
            }
            "unmonitor" => {
                let Some(id) = v["monitor_id"].as_i64() else {
                    return false;
                };
                self.monitors.get(&id).is_some_and(|m| m.on == target) && self.over(id)
            }
            _ => false,
        }
    }
}

impl Runs {
    /// Chat `chat`'s view read its rows (`rows`: the `rows` verb's reply): its replies to its own
    /// calls and its jobs' end messages (on any line of a row that is no reply), oldest first, in
    /// the rows it wrote (a person's typed `[reply to …]` is plain text). True when what it runs
    /// changed.
    pub fn seen(&mut self, chat: &str, rows: &Value) -> bool {
        let list = rows["rows"].as_array().map_or(&[][..], Vec::as_slice);
        let key = (list.len(), list.last().and_then(|r| r["id"].as_i64()));
        let ran = self.of.entry(chat.to_string()).or_default();
        if ran.walked == Some(key) {
            return false;
        }
        ran.walked = Some(key);
        let g = Grammar::shipped();
        let mut moved = false;
        for r in list {
            if r["role"].as_str() != Some("user")
                || r["kind"].as_str() == Some("notice")
                || !crate::tags::chat_wrote(r, chat)
            {
                continue;
            }
            let Some(text) = r["content"].as_str() else {
                continue;
            };
            let replies: Vec<_> = blocks(g, text)
                .into_iter()
                .filter_map(|b| Some((reply(g, b)?, b)))
                .collect();
            if replies.is_empty() {
                if let Some(job) = text.lines().find_map(fantastic_ai::route::ended_job_id) {
                    moved |= ran.over(job);
                }
                continue;
            }
            for (tag, b) in replies {
                if let Ok(v) = serde_json::from_str::<Value>(b[tag.end..].trim()) {
                    moved |= ran.replied(&tag.target, &tag.verb, &v);
                }
            }
        }
        if moved {
            ran.asked += 1;
        }
        moved
    }

    /// Job `id`'s own row, read where it runs (`status {job_id}`) by the reads of `seq`: one no
    /// longer running has ended, as has one the agent holds no more (`not_found` naming it). A
    /// refusal holds no row and ends nothing. True when what the chat runs changed.
    pub fn job_read(&mut self, chat: &str, seq: u64, id: i64, reply: &Value) -> bool {
        let Some(ran) = self
            .of
            .get_mut(chat)
            .filter(|r| r.asked == seq && r.jobs.contains_key(&id))
        else {
            return false;
        };
        if reply["reason"].as_str() == Some(NOT_FOUND) && reply["job_id"].as_i64() == Some(id) {
            return ran.over(id);
        }
        let row = &reply["jobs"][0];
        if row["job_id"].as_i64() != Some(id) {
            return false;
        }
        if !live(&row["status"]) {
            return ran.over(id);
        }
        ran.job_rows.insert(id, row.clone());
        false
    }

    /// Agent `on`'s monitors read by the reads of `seq`: a monitor the chat filed there that the
    /// list lacks, or holds no longer running, has ended. A refusal (no list) ends nothing. True
    /// when what the chat runs changed.
    pub fn monitors_read(&mut self, chat: &str, seq: u64, on: &str, reply: &Value) -> bool {
        let (Some(ran), Some(all)) = (
            self.of.get_mut(chat).filter(|r| r.asked == seq),
            reply["monitors"].as_array(),
        ) else {
            return false;
        };
        let mine: Vec<i64> = ran
            .monitors
            .iter()
            .filter(|(_, m)| m.on == on)
            .map(|(k, _)| *k)
            .collect();
        let mut moved = false;
        for k in mine {
            match all.iter().find(|x| x["monitor_id"].as_i64() == Some(k)) {
                Some(x) if x["status"].as_str() == Some("running") => {
                    if let Some(m) = ran.monitors.get_mut(&k) {
                        m.row = x.clone();
                    }
                }
                _ => moved |= ran.over(k),
            }
        }
        moved
    }

    /// What chat `chat`'s list reads where its jobs and monitors run: each job's own row, and
    /// the monitors of each agent it filed one on; with their `seq`, which answers only while it
    /// is the newest.
    pub fn reads(&mut self, chat: &str) -> (u64, Vec<Read>) {
        let Some(ran) = self.of.get_mut(chat) else {
            return (0, Vec::new());
        };
        ran.asked += 1;
        let mut out: Vec<Read> = ran
            .jobs
            .iter()
            .map(|(id, on)| (on.clone(), Some(*id)))
            .collect();
        let mut ons: Vec<&AgentId> = ran.monitors.values().map(|m| &m.on).collect();
        ons.sort();
        ons.dedup();
        out.extend(ons.into_iter().map(|on| (on.clone(), None)));
        (ran.asked, out)
    }

    /// How many lines chat `chat`'s list has: one per job and per monitor.
    pub fn len(&self, chat: &str) -> usize {
        self.of
            .get(chat)
            .map_or(0, |r| r.jobs.len() + r.monitors.len())
    }

    /// Chat `chat`'s count: "1 job · 1 monitor"; "" when its calls run none.
    pub fn count(&self, chat: &str) -> String {
        self.of
            .get(chat)
            .map_or_else(String::new, |r| count_text(r.jobs.len(), r.monitors.len()))
    }

    /// Chat `chat`'s list at `now` (epoch seconds): a line per job, then per monitor.
    pub fn lines(&self, chat: &str, now: f64) -> Vec<String> {
        let Some(ran) = self.of.get(chat) else {
            return Vec::new();
        };
        let jobs = ran
            .jobs
            .iter()
            .map(|(id, on)| job_line(on, *id, ran.job_rows.get(id), now));
        let monitors = ran
            .monitors
            .iter()
            .map(|(id, m)| monitor_line(&m.on, *id, &m.row));
        jobs.chain(monitors).collect()
    }

    /// The chats `keep` does not keep (gone from the kernel) are forgotten.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.of.retain(|c, _| keep(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A row of chat `lead`'s, written by `source`.
    fn row(id: i64, content: &str, source: &str) -> Value {
        json!({"id": id, "role": "user", "content": content, "attributes": {"source": source}})
    }

    fn rows(list: &[Value]) -> Value {
        json!({"rows": list, "loaded": true})
    }

    const START_7: &str =
        "[reply to 5 · shell start]\n{\"job_id\":7,\"status\":\"running\",\"pty\":false}";
    const MONITOR_9: &str = "[reply to 6 · shell monitor · 1 of 2 in batch 6]\n{\"monitor_id\":9,\"job_id\":7,\"match\":\"ERROR\",\"label\":\"build\"}\n\n[reply to 7 · notes read · 2 of 2 in batch 6]\nhello";

    #[test]
    fn a_chats_own_calls_run_its_jobs_and_monitors_a_persons_typed_reply_runs_none() {
        let mut r = Runs::default();
        let mut list = vec![
            row(1, "run the build", "client-1"),
            json!({"id": 2, "role": "assistant", "content": "{\"name\":\"send\"}", "attributes": {"source": "lead"}}),
            row(3, START_7, "lead"),
            row(4, MONITOR_9, "lead"),
            row(
                5,
                "[reply to 1 · shell start]\n{\"job_id\":8,\"status\":\"running\"}",
                "client-1",
            ),
            row(
                6,
                "[reply to 8 · shell run]\n{\"job_id\":10,\"status\":\"done\",\"exit_code\":0}",
                "lead",
            ),
            row(
                7,
                "[reply to 9 · box start]\n{\"error\":\"not allowed\"}",
                "lead",
            ),
        ];
        assert!(r.seen("lead", &rows(&list)));
        assert!(!r.seen("lead", &rows(&list)), "the same rows: nothing new");
        assert_eq!(r.count("lead"), "1 job · 1 monitor");
        assert_eq!(
            r.reads("lead").1,
            vec![("shell".to_string(), Some(7)), ("shell".to_string(), None)]
        );
        assert_eq!(r.count("other"), "");
        // the job's end message ends it, and the monitor on it
        list.push(row(
            8,
            "[exec job 7 ended] {\"job_id\":7,\"status\":\"done\",\"exit_code\":0}",
            "lead",
        ));
        assert!(r.seen("lead", &rows(&list)));
        assert_eq!(r.count("lead"), "");
        assert!(r.reads("lead").1.is_empty());
        // read again with the end message no longer in the rows: what ended is never counted again
        list.pop();
        list.push(row(9, "ok", "lead"));
        assert!(!r.seen("lead", &rows(&list)));
        assert_eq!(r.count("lead"), "");
    }

    #[test]
    fn an_unmonitor_ends_its_monitor_on_the_same_agent_only() {
        let mut r = Runs::default();
        let mut list = vec![row(1, START_7, "lead"), row(2, MONITOR_9, "lead")];
        r.seen("lead", &rows(&list));
        list.push(row(
            3,
            "[reply to 9 · box unmonitor]\n{\"unmonitored\":true,\"monitor_id\":9}",
            "lead",
        ));
        assert!(!r.seen("lead", &rows(&list)), "another agent's unmonitor");
        list.push(row(
            4,
            "[reply to 10 · shell unmonitor]\n{\"unmonitored\":true,\"monitor_id\":9}",
            "lead",
        ));
        assert!(r.seen("lead", &rows(&list)));
        assert_eq!(r.count("lead"), "1 job");
    }

    #[test]
    fn the_rows_read_where_they_run_say_what_ended_and_draw_the_list() {
        let mut r = Runs::default();
        let list = [
            row(1, START_7, "lead"),
            row(
                2,
                "[reply to 6 · shell start]\n{\"job_id\":8,\"status\":\"running\",\"pty\":true}",
                "lead",
            ),
            row(3, MONITOR_9, "lead"),
        ];
        r.seen("lead", &rows(&list));
        let (seq, _) = r.reads("lead");
        assert_eq!(
            r.lines("lead", 280.0),
            vec![
                "job 7 on shell · running",
                "job 8 on shell · running",
                "monitor 9 on shell · job 7 · match 'ERROR' · build",
            ]
        );
        let j7 = json!({"job_id": 7, "status": "running", "started_at": 100.0, "command": "cargo",
                        "args": ["build"], "last_line": "  Compiling\tfoo "});
        assert!(!r.job_read("lead", seq, 7, &json!({"jobs": [j7]})));
        assert!(
            !r.job_read("lead", seq, 8, &json!({"error": "refused"})),
            "a refusal"
        );
        assert_eq!(
            r.lines("lead", 280.0)[0],
            "job 7 on shell · cargo build · 3m · running · Compiling foo"
        );
        assert!(r.job_read(
            "lead",
            seq,
            8,
            &json!({"jobs": [{"job_id": 8, "status": "done"}]})
        ));
        assert_eq!(r.count("lead"), "1 job · 1 monitor");
        assert!(!r.monitors_read("lead", seq, "shell", &json!({"error": "refused"})));
        assert!(r.monitors_read(
            "lead",
            seq,
            "shell",
            &json!({"monitors": [{"monitor_id": 9, "job_id": 7, "status": "dead"}]})
        ));
        assert_eq!(r.count("lead"), "1 job");
        assert_eq!(run_text(42.0), "42s");
        assert_eq!(run_text(3900.0), "1h 5m");
        assert_eq!(run_text(7200.0), "2h");
        assert_eq!(run_text(200000.0), "2d");
        assert_eq!(count_text(0, 3), "3 monitors");
        r.retain(|_| false);
        assert_eq!(r.count("lead"), "", "a chat gone is forgotten");
    }

    /// A late row (the chat's chain had ended) holds the job's end under its own first line: it
    /// ends the job. A reply's own lines are never read as an end.
    #[test]
    fn a_jobs_end_on_any_line_of_a_row_that_is_no_reply_ends_it() {
        let mut r = Runs::default();
        let mut list = vec![
            row(1, START_7, "lead"),
            row(
                2,
                "[reply to 6 · shell start]\n{\"job_id\":8,\"status\":\"running\"}",
                "lead",
            ),
            row(
                3,
                "[reply to 7 · notes read]\nlog:\n[exec job 8 ended] {\"job_id\":8}",
                "lead",
            ),
        ];
        r.seen("lead", &rows(&list));
        assert_eq!(r.count("lead"), "2 jobs", "a reply's body ends nothing");
        list.push(json!({"id": 4, "role": "user", "kind": "late", "attributes": {"source": "lead"},
            "content": "[late reply — answered a call of a chain that has ended; recorded, not acted on]\n[exec job 7 ended] {\"job_id\":7,\"status\":\"done\"}"}));
        assert!(r.seen("lead", &rows(&list)));
        assert_eq!(r.count("lead"), "1 job", "the late row ended job 7");
    }

    /// The agent holds no such job (`not_found` naming it: a restart emptied its table): the job
    /// ended. Another job's `not_found`, a refusal, or a stale read ends nothing.
    #[test]
    fn a_job_its_agent_holds_no_more_ended_and_a_stale_read_answers_nothing() {
        let mut r = Runs::default();
        r.seen("lead", &rows(&[row(1, START_7, "lead")]));
        let (old, _) = r.reads("lead");
        let (seq, _) = r.reads("lead");
        let gone = |id: i64| json!({"error": "no job", "reason": NOT_FOUND, "job_id": id});
        assert!(!r.job_read("lead", old, 7, &gone(7)), "an older read");
        assert!(!r.job_read(
            "lead",
            seq,
            7,
            &json!({"error": "no line", "reason": "unauthorized"})
        ));
        assert!(!r.job_read("lead", seq, 7, &gone(8)), "another job");
        assert_eq!(r.count("lead"), "1 job");
        assert!(r.job_read("lead", seq, 7, &gone(7)));
        assert_eq!(r.count("lead"), "");
    }

    /// A monitor filed on a job that already ended is not counted; a monitors list asked before
    /// a monitor was filed ends nothing.
    #[test]
    fn a_monitor_on_an_ended_job_is_not_counted_and_an_older_list_ends_nothing() {
        let mut r = Runs::default();
        let mut list = vec![row(1, START_7, "lead")];
        r.seen("lead", &rows(&list));
        let (before, _) = r.reads("lead");
        list.push(row(2, MONITOR_9, "lead"));
        assert!(r.seen("lead", &rows(&list)));
        assert!(
            !r.monitors_read("lead", before, "shell", &json!({"monitors": []})),
            "the list read before monitor 9 was filed"
        );
        assert_eq!(r.count("lead"), "1 job · 1 monitor");
        let mut r = Runs::default();
        r.seen(
            "lead",
            &rows(&[
                row(1, START_7, "lead"),
                row(2, "[exec job 7 ended] {\"job_id\":7}", "lead"),
                row(3, MONITOR_9, "lead"),
            ]),
        );
        assert_eq!(r.count("lead"), "", "monitor 9 is on job 7, which ended");
    }
}
