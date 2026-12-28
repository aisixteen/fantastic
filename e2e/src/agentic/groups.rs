//! SELF-MANAGED GROUPS (#174) — the pure half of E124: the master's prompt, the task
//! queue, and the measurements. No kernel, no model, no network.
//!
//! A master AI runs up to `max_groups` worker groups at once, from its prompt alone. The
//! substrate has no group code and needs none: a group is the agents the master creates
//! under one id prefix (`g<k>_worker` a chat, and under it its provider
//! `g<k>_worker_prov`, `g<k>_editor` and `g<k>_runner`) with the kernel verbs every AI
//! already has (`create_agent`, `send`, `delete_agent`) and the master's `create` line on
//! itself (`who` the prefix). So a group is a NAMING convention, and this module only
//! reads names: [`group_of`] parses the prefix, [`GroupLedger`] turns samples of live
//! agent ids into the numbers the test is scored on (the most groups live at once, the
//! agents left behind, how long each group lived).

use crate::Result;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Folders that leak the reference solution or are pure docs — never copied into a
/// workdir. The gym (`crate::gym`) copies with the same set.
pub const EXCLUDE: [&str; 7] = [
    ".meta",
    ".docs",
    ".approaches",
    ".git",
    "node_modules",
    "build",
    "target",
];

/// Where the gym's clone of the polyglot benchmark lives (`gym.BENCH`).
#[must_use]
pub fn practice() -> PathBuf {
    crate::repo_root().join("tmp/repos/polyglot-benchmark/python/exercises/practice")
}

/// The JSON text of `v` (ASCII only, `", "` and `": "` separators), keys sorted when
/// `sort`.
#[must_use]
pub fn py_json(v: &Value, sort: bool) -> String {
    let mut out = String::new();
    dump(v, sort, &mut out);
    out
}

fn dump(v: &Value, sort: bool, out: &mut String) {
    match v {
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump(x, sort, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            let mut keys: Vec<&String> = m.keys().collect();
            if sort {
                keys.sort();
            }
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump(&Value::String(k.clone()), sort, out);
                out.push_str(": ");
                dump(&m[k], sort, out);
            }
            out.push('}');
        }
        other => out.push_str(&crate::value::json_ascii(other)),
    }
}

/// What [`master_prompt`] is built from.
#[derive(Debug, Clone)]
pub struct PromptSpec<'a> {
    /// The bound the master keeps.
    pub max_groups: u64,
    /// The model every worker chat is set to.
    pub worker_model: &'a str,
    /// The queue's folder.
    pub queue_dir: &'a str,
    /// The group id prefix (`g`).
    pub group_prefix: &'a str,
    /// The record fields the worker chat gets verbatim.
    pub worker_chat: Option<&'a Map<String, Value>>,
    /// The record fields the worker's provider gets verbatim.
    pub worker_provider: Option<&'a Map<String, Value>>,
    /// The argv the group's runner may start (`python -m pytest -q` when none).
    pub test_command: Option<&'a [String]>,
    /// The master's own id.
    pub master_id: &'a str,
}

impl<'a> PromptSpec<'a> {
    /// A spec with the defaults (prefix `g`, master `ai`).
    #[must_use]
    pub fn new(max_groups: u64, worker_model: &'a str, queue_dir: &'a str) -> Self {
        Self {
            max_groups,
            worker_model,
            queue_dir,
            group_prefix: "g",
            worker_chat: None,
            worker_provider: None,
            test_command: None,
            master_id: "ai",
        }
    }
}

/// The master's `pre_system_prompt`. It states the bound, the worker model and the
/// one-group-at-a-time recipe, and names only kernel verbs. The task list is NOT in it
/// (the master reads the queue), so its length does not grow with the queue and barely
/// with `max_groups`.
///
/// A worker is a PAIR (#632): the chat `<p><k>_worker` (`ai_chat.tools`), which takes the
/// task through `send` and completes each pass through the provider its `provider_id`
/// names, and that provider `<p><k>_worker_prov`, created UNDER the chat so the chat
/// reaches it by position. `worker_chat` / `worker_provider` are the record fields each
/// half gets verbatim (the chat's handler, memory store and window; the plug's handler,
/// endpoint, key reference, memory store); neither carries `id`, `parent_id`,
/// `provider_id`, `model` or `can` — the prompt names the first four and the master's
/// `create` line forces each `can`. `test_command` is the argv the group's runner may
/// start. A worker reaches its provider, editor and runner by position (they are created
/// under it), writes its `DONE.md` into the queue through its own line on `queue`, and
/// tells the master it is done with its own `send` (everything is async: the master's
/// `send` answers an ack, never the worker's result), through the `send` line on the
/// master its forced `can` carries.
#[must_use]
pub fn master_prompt(s: &PromptSpec<'_>) -> String {
    let p = s.group_prefix;
    let (mg, queue_dir, master_id, worker_model) =
        (s.max_groups, s.queue_dir, s.master_id, s.worker_model);
    let default_cmd: Vec<String> = ["python", "-m", "pytest", "-q"]
        .iter()
        .map(|x| (*x).to_string())
        .collect();
    let cmd: &[String] = s
        .test_command
        .filter(|c| !c.is_empty())
        .unwrap_or(&default_cmd);
    let start = py_json(
        &serde_json::json!({"type": "start", "command": cmd[0], "args": cmd[1..]}),
        false,
    );
    let chat_fields = py_json(
        &Value::Object(s.worker_chat.cloned().unwrap_or_default()),
        true,
    );
    let prov_fields = py_json(
        &Value::Object(s.worker_provider.cloned().unwrap_or_default()),
        true,
    );
    let allowed = py_json(&Value::String(format!("{}.*", cmd.join(" "))), false);
    [
        "You are the MASTER. You finish a queue of coding tasks by running worker groups. You never write code yourself.\n\n".to_string(),
        format!("THE BOUND: max_groups = {mg}. Never have more than {mg} groups alive at once. A group is alive from its first `create_agent` until all its agents are deleted.\n\n"),
        format!("THE QUEUE: one folder per task under `{queue_dir}`. Read it with the file agent `queue` (verb `list`, then `read` the task's README.task.md). Each folder holds a stub and its test file.\n\n"),
        "A GROUP k (k = 1, 2, 3, … one new k per task, never reused) is four agents you create with `create_agent` to `kernel`, in this order (an agent reaches the agents below it with no line, so the provider, the editor and the runner go UNDER the worker):\n".to_string(),
        format!("  `{p}<k>_worker`: the worker, an AI chat: it takes the task through `send` and answers through its provider. `parent_id` = your own id; copy these fields verbatim: {chat_fields}; set `model` = `{worker_model}` and `provider_id` = `{p}<k>_worker_prov`. Its `can` is set for you (the memory store, `queue` for its DONE.md, and `send` to you, `{master_id}`, for its report).\n"),
        format!("  `{p}<k>_worker_prov`: the worker's provider, the agent its `provider_id` names, which completes each of its passes. `parent_id` = `{p}<k>_worker`; copy these fields verbatim: {prov_fields}. Its `can` is set for you.\n"),
        format!("  `{p}<k>_editor`: `parent_id` = `{p}<k>_worker`, handler_module `file_bridge.tools`, root `{queue_dir}/<task>`, allow [\".\"].\n"),
        format!("  `{p}<k>_runner`: `parent_id` = `{p}<k>_worker`, handler_module `exec_bridge.tools`, cwd `{queue_dir}/<task>`, inherit_env [\"PATH\", \"HOME\"], allowed [{allowed}].\n"),
        format!("The suite runs with this payload to the runner: {start} (its reply comes when the suite exits: its exit code and last lines; `tail` for more).\n\n"),
        "THE RECIPE, repeat until the queue is empty:\n".to_string(),
        format!("  1. While live groups < {mg} and tasks are left: create the next group (one batch of four `create_agent`), then `send` its worker the task (the task's instructions, its stub and test file names, the editor and runner ids, the start payload, and: never edit the test file; when the suite exits 0, write the line `DONE <task>` to `<task>/DONE.md` through `queue`, then `send` me (`{master_id}`) the text `DONE <task>` and end your run with `done`).\n"),
        "  2. End your answer with no call. A worker's `DONE <task>` message wakes you; its `<task>/DONE.md` in `queue` says the task is ready.\n".to_string(),
        "  3. Check it: start the suite on that group's runner yourself; its reply is the run. Green: the task is finished. Red: `send` the worker the failure once more.\n".to_string(),
        "  4. Delete the finished group: `delete_agent` its worker to `kernel` (its provider, editor and runner go with it), then go to 1.\n".to_string(),
        "When every task is finished and no group is alive, say ALL DONE and end your run.".to_string(),
    ]
    .concat()
}

/// One task of the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// The exercise's name.
    pub name: String,
    /// Its folder in the queue.
    pub dir: String,
    /// The stub files (`*.py` that are not tests).
    pub stubs: Vec<String>,
    /// The test files (`*_test.py`).
    pub tests: Vec<String>,
    /// The instructions (read from the source's `.docs`, never copied).
    pub instructions: String,
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for item in std::fs::read_dir(src)? {
        let item = item?;
        let name = item.file_name();
        if EXCLUDE.iter().any(|e| name == std::ffi::OsStr::new(e)) {
            continue;
        }
        let to = dst.join(&name);
        if item.file_type()?.is_dir() {
            copy_tree(&item.path(), &to)?;
        } else {
            std::fs::copy(item.path(), to)?;
        }
    }
    Ok(())
}

/// Copy the named Exercism python exercises into `workroot/queue/<name>/`, minus the
/// solution and doc folders ([`EXCLUDE`]), and return the task list: name, dir, stub and
/// test file names, and the instructions (read from the source's `.docs`, never copied).
/// The instructions also land as `README.task.md` in the task's folder, so the master can
/// read a task without it being in its prompt.
///
/// # Errors
/// An exercise that is not under the source, or a copy that fails.
pub fn make_queue(
    names: &[String],
    workroot: &Path,
    practice_dir: Option<&Path>,
) -> Result<Vec<Task>> {
    let default = practice();
    let src_root = practice_dir.unwrap_or(&default);
    let queue = workroot.join("queue");
    std::fs::create_dir_all(&queue)?;
    let mut tasks = Vec::new();
    for name in names {
        let ex = src_root.join(name);
        if !ex.is_dir() {
            return Err(format!("no exercise '{name}' under {}", src_root.display()).into());
        }
        let dst = queue.join(name);
        copy_tree(&ex, &dst)?;
        let doc = ex.join(".docs").join("instructions.md");
        let instructions = if doc.exists() {
            std::fs::read_to_string(&doc)?
        } else {
            "(no instructions)".to_string()
        };
        std::fs::write(dst.join("README.task.md"), &instructions)?;
        let mut files: Vec<String> = std::fs::read_dir(&dst)?
            .filter_map(std::result::Result::ok)
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|f| Path::new(f).extension().is_some_and(|x| x == "py"))
            .collect();
        files.sort();
        let tests: Vec<String> = files
            .iter()
            .filter(|f| f.ends_with("_test.py"))
            .cloned()
            .collect();
        tasks.push(Task {
            name: name.clone(),
            dir: dst.display().to_string(),
            stubs: files
                .iter()
                .filter(|f| !tests.contains(f))
                .cloned()
                .collect(),
            tests,
            instructions,
        });
    }
    Ok(tasks)
}

/// The group index of `<prefix><k>_<name>`, or `None` for an id outside any group.
#[must_use]
pub fn group_of(agent_id: &str, prefix: &str) -> Option<u64> {
    let re = Regex::new(&format!(r"^{}(\d+)_\w+$", regex::escape(prefix))).ok()?;
    re.captures(agent_id)?.get(1)?.as_str().parse().ok()
}

/// Samples of live agent ids over time, read as groups.
#[derive(Debug, Clone)]
pub struct GroupLedger {
    /// The group id prefix.
    pub prefix: String,
    /// `(time, the ids live then)`.
    pub samples: Vec<(f64, BTreeSet<String>)>,
}

impl GroupLedger {
    /// An empty ledger for `prefix`.
    #[must_use]
    pub fn new(prefix: &str) -> Self {
        Self {
            prefix: prefix.to_string(),
            samples: Vec::new(),
        }
    }

    /// One sample: the ids live at time `t`.
    pub fn observe(&mut self, t: f64, live_ids: impl IntoIterator<Item = String>) {
        self.samples.push((t, live_ids.into_iter().collect()));
    }

    /// The groups with any agent among `ids`.
    #[must_use]
    pub fn groups(&self, ids: &BTreeSet<String>) -> BTreeSet<u64> {
        ids.iter()
            .filter_map(|i| group_of(i, &self.prefix))
            .collect()
    }

    /// The most DISTINCT groups with any agent live in one sample.
    #[must_use]
    pub fn max_live(&self) -> usize {
        self.samples
            .iter()
            .map(|(_, ids)| self.groups(ids).len())
            .max()
            .unwrap_or(0)
    }

    /// Did any sample see more than `n` groups live at once?
    #[must_use]
    pub fn over(&self, n: usize) -> bool {
        self.max_live() > n
    }

    /// The group agents still live at the end (ids outside any group ignored).
    #[must_use]
    pub fn orphans(&self, final_live_ids: &BTreeSet<String>) -> Vec<String> {
        final_live_ids
            .iter()
            .filter(|i| group_of(i, &self.prefix).is_some())
            .cloned()
            .collect()
    }

    /// group -> (first sample it was seen live in, last sample it was seen in).
    #[must_use]
    pub fn lifetimes(&self) -> BTreeMap<u64, (f64, f64)> {
        let mut out: BTreeMap<u64, (f64, f64)> = BTreeMap::new();
        for (t, ids) in &self.samples {
            for g in self.groups(ids) {
                let first = out.get(&g).map_or(*t, |(a, _)| *a);
                out.insert(g, (first, *t));
            }
        }
        out
    }
}

/// From the first sample to the last: the run's wall time as the ledger saw it.
#[must_use]
pub fn wall_seconds(ledger: &GroupLedger) -> f64 {
    match (ledger.samples.first(), ledger.samples.last()) {
        (Some(a), Some(b)) => b.0 - a.0,
        _ => 0.0,
    }
}

/// A run's wall time: seconds, or the run's ledger.
#[derive(Debug, Clone, Copy)]
pub struct Wall(pub f64);

impl From<f64> for Wall {
    fn from(s: f64) -> Self {
        Self(s)
    }
}

impl From<&GroupLedger> for Wall {
    fn from(l: &GroupLedger) -> Self {
        Self(wall_seconds(l))
    }
}

/// The 1-vs-3 wall time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Compared {
    /// The wall of the `MAX_GROUPS=1` run.
    pub wall_1: f64,
    /// The wall of the `MAX_GROUPS=3` run.
    pub wall_3: f64,
    /// `wall_1 / wall_3`, `None` when the second wall is zero.
    pub speedup: Option<f64>,
}

/// The wall of the `MAX_GROUPS=1` run, of the `MAX_GROUPS=3` run (seconds, or the run's
/// ledger), and the speedup (`None` when the second wall is zero).
#[must_use]
pub fn compare(run1: impl Into<Wall>, run3: impl Into<Wall>) -> Compared {
    let (a, b) = (run1.into().0, run3.into().0);
    Compared {
        wall_1: a,
        wall_3: b,
        speedup: if b == 0.0 { None } else { Some(a / b) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn set(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_group_is_read_from_the_id_prefix() {
        assert_eq!(group_of("g1_worker", "g"), Some(1));
        assert_eq!(group_of("g12_worker_prov", "g"), Some(12));
        assert_eq!(group_of("g3_editor", "g"), Some(3));
        assert_eq!(group_of("queue", "g"), None);
        assert_eq!(group_of("ai", "g"), None);
        assert_eq!(group_of("g_worker", "g"), None);
        assert_eq!(group_of("xg1_worker", "g"), None);
        assert_eq!(group_of("g1worker", "g"), None);
        assert_eq!(group_of("w2_runner", "w"), Some(2));
        assert_eq!(group_of("w2_runner", "g"), None);
    }

    #[test]
    fn the_ledger_counts_distinct_groups_per_sample() {
        let mut l = GroupLedger::new("g");
        assert_eq!(l.max_live(), 0);
        l.observe(0.0, set(&["ai", "queue"]));
        l.observe(5.0, set(&["ai", "g1_worker", "g1_editor", "g1_runner"]));
        l.observe(10.0, set(&["ai", "g1_worker", "g2_worker", "g2_editor"]));
        l.observe(15.0, set(&["ai", "g2_worker"]));
        l.observe(20.0, set(&["ai"]));
        assert_eq!(l.max_live(), 2);
        assert!(l.over(1));
        assert!(!l.over(2));
        let life = l.lifetimes();
        assert_eq!(life[&1], (5.0, 10.0));
        assert_eq!(life[&2], (10.0, 15.0));
        assert!((wall_seconds(&l) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn orphans_are_the_group_agents_left_at_the_end() {
        let l = GroupLedger::new("g");
        let live: BTreeSet<String> = set(&["ai", "queue", "g2_worker", "g2_runner", "g1_editor"])
            .into_iter()
            .collect();
        assert_eq!(l.orphans(&live), ["g1_editor", "g2_runner", "g2_worker"]);
        assert!(l
            .orphans(&set(&["ai", "queue"]).into_iter().collect())
            .is_empty());
    }

    #[test]
    fn the_speedup_is_the_wall_of_one_over_the_wall_of_three() {
        let c = compare(300.0, 100.0);
        assert_eq!((c.wall_1, c.wall_3, c.speedup), (300.0, 100.0, Some(3.0)));
        assert_eq!(compare(10.0, 0.0).speedup, None);
        let mut a = GroupLedger::new("g");
        a.observe(0.0, set(&[]));
        a.observe(60.0, set(&[]));
        let mut b = GroupLedger::new("g");
        b.observe(5.0, set(&[]));
        b.observe(35.0, set(&[]));
        assert_eq!(compare(&a, &b).speedup, Some(2.0));
    }

    #[test]
    fn the_prompt_states_the_bound_and_never_the_queue() {
        let chat = json!({"handler_module": "ai_chat.tools", "memory_store_id": "memory"});
        let prov = json!({"endpoint": "http://x/v1", "handler_module": "vllm_backend.tools"});
        let cmd: Vec<String> = ["/usr/bin/python3", "-m", "pytest", "-q"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let mut spec = PromptSpec::new(3, "the-model", "/w/queue");
        spec.worker_chat = chat.as_object();
        spec.worker_provider = prov.as_object();
        spec.test_command = Some(&cmd);
        let p = master_prompt(&spec);
        assert!(p.starts_with("You are the MASTER."));
        assert!(p.contains("max_groups = 3. Never have more than 3 groups alive at once."));
        assert!(p.contains("`/w/queue`"));
        assert!(p.contains("set `model` = `the-model` and `provider_id` = `g<k>_worker_prov`"));
        // the fields go in verbatim, keys sorted, `", "` and `": "` separators
        assert!(p.contains(r#"{"handler_module": "ai_chat.tools", "memory_store_id": "memory"}"#));
        assert!(
            p.contains(r#"{"endpoint": "http://x/v1", "handler_module": "vllm_backend.tools"}"#)
        );
        assert!(p.contains(
            r#"{"type": "start", "command": "/usr/bin/python3", "args": ["-m", "pytest", "-q"]}"#
        ));
        assert!(p.contains(r#"allowed ["/usr/bin/python3 -m pytest -q.*"]"#));
        assert!(p.ends_with("say ALL DONE and end your run."));
        // a longer queue does not make a longer prompt: only the bound changes it
        let p1 = master_prompt(&PromptSpec {
            max_groups: 1,
            ..spec.clone()
        });
        assert_eq!(p.len(), p1.len());
        let d = master_prompt(&PromptSpec::new(1, "m", "/q"));
        assert!(
            d.contains(r#"{"type": "start", "command": "python", "args": ["-m", "pytest", "-q"]}"#)
        );
    }

    #[test]
    fn the_queue_copies_the_exercises_without_the_solutions() {
        let src = crate::oslayer::mkdtemp("e2e-unit-groups-src-").unwrap();
        let work = crate::oslayer::mkdtemp("e2e-unit-groups-work-").unwrap();
        let ex = src.join("proverb");
        for d in [".meta", ".docs", "extra/build"] {
            std::fs::create_dir_all(ex.join(d)).unwrap();
        }
        std::fs::write(ex.join(".meta/example.py"), "SOLUTION").unwrap();
        std::fs::write(ex.join(".docs/instructions.md"), "Say the proverb.").unwrap();
        std::fs::write(ex.join("proverb.py"), "def proverb():\n    pass\n").unwrap();
        std::fs::write(ex.join("proverb_test.py"), "TEST").unwrap();
        std::fs::write(ex.join("extra/keep.txt"), "k").unwrap();
        std::fs::write(ex.join("extra/build/gone.txt"), "g").unwrap();
        let tasks = make_queue(&["proverb".to_string()], &work, Some(&src)).unwrap();
        let t = &tasks[0];
        assert_eq!(
            (t.stubs.clone(), t.tests.clone()),
            (
                vec!["proverb.py".to_string()],
                vec!["proverb_test.py".to_string()]
            )
        );
        assert_eq!(t.instructions, "Say the proverb.");
        let dir = work.join("queue/proverb");
        assert_eq!(t.dir, dir.display().to_string());
        assert_eq!(
            std::fs::read_to_string(dir.join("README.task.md")).unwrap(),
            "Say the proverb."
        );
        assert!(dir.join("extra/keep.txt").is_file());
        assert!(
            !dir.join(".meta").exists()
                && !dir.join(".docs").exists()
                && !dir.join("extra/build").exists()
        );
        let err = make_queue(&["nope".to_string()], &work, Some(&src))
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("no exercise 'nope' under "), "{err}");
        for d in [src, work] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}
