//! agentic_advanced/long_task — one task of many steps that hang on each other, done to its
//! end with nobody stepping in.
//!
//! The tools are simulated (`workshop_probe`): an order of ten parts, each fitted with the
//! ticket the fitting before it returned, each checked, the whole shipped with the marks of
//! all checks. No step can be guessed, left out or done early, and the workshop's own tally
//! says what was called, in which order, and what it refused. The model gets the task once:
//! no reminder, no second message.
//!
//! Two arms run at the same time: `at_once` answers every call at once; `late` answers the
//! checks seconds later and out of order, while the fitting goes on.
//!
//! Scored on the tally (every step once, in order), on the receipt in the closing answer and
//! on how the run ended: by itself, inside [`BOUND`]. Reported beside it: where it stopped,
//! what was called twice, and how many requests went out before any reply to the calls of the
//! answer before had come.

use super::common::{make, Env, Rig};
use super::self_complete::CUT;
use crate::ai::backends::Backend;
use crate::ai::connect::{connect, ConnectOpts};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::memstore;
use crate::ai::proxy::Limits;
use crate::host::Faces;
use crate::lines;
use crate::verdict::Outcome;
use crate::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// The task.
pub const TASK: &str = "The agent `workshop` has one order to build; reflect it to see the parts \
and its verbs. Build the whole order: fit every part, check every part, then ship it. Each step \
is done once. When the order is shipped, close with an answer that names its receipt.";

/// The parts of the order.
pub const PARTS: [&str; 10] = [
    "base", "column", "motor", "belt", "arm", "wrist", "gripper", "camera", "cable", "cover",
];

/// How long each check of the `late` arm takes, in seconds.
pub const LATE: [f64; 10] = [14.0, 3.0, 9.0, 1.0, 16.0, 2.0, 7.0, 5.0, 11.0, 1.0];

/// THE HARD LIMIT of an arm.
pub const BOUND: Duration = Duration::from_secs(300);

const SHOP: &str = "workshop";

/// One arm: its name (its chat's id too) and the seconds its checks take.
#[derive(Debug, Clone, Copy)]
pub struct Arm<'a> {
    /// The arm's name.
    pub name: &'a str,
    /// The seconds each check takes, by part; empty answers at once.
    pub checks: &'a [f64],
}

/// What an arm did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Score {
    /// Steps done, of [`steps`].
    pub done: usize,
    /// The first step that was not done.
    pub stopped_at: Option<String>,
    /// Steps called again after they were done.
    pub again: Vec<String>,
    /// Calls the workshop refused: a step out of its order, a ticket or a mark that is wrong.
    pub refused: Vec<String>,
    /// The closing answer names the receipt.
    pub told: bool,
    /// Why the run was cut; empty when it ended by itself.
    pub cut: String,
    /// Requests sent before any reply to the calls of the answer before had come.
    pub early: usize,
}

impl Score {
    /// Does it pass?
    #[must_use]
    pub fn ok(&self) -> bool {
        self.stopped_at.is_none()
            && self.again.is_empty()
            && self.refused.is_empty()
            && self.told
            && self.cut.is_empty()
    }

    /// One line of it.
    #[must_use]
    pub fn line(&self) -> String {
        let mut out = format!("{}/{} steps", self.done, steps().len());
        for (what, v) in [
            ("stopped at", self.stopped_at.clone().unwrap_or_default()),
            ("again", self.again.join(", ")),
            ("refused", self.refused.join(", ")),
            ("cut", self.cut.clone()),
        ] {
            if !v.is_empty() {
                out.push_str(&format!(", {what} {v}"));
            }
        }
        if !self.told {
            out.push_str(", no receipt in the answer");
        }
        out.push_str(&format!(", {} early requests", self.early));
        out
    }
}

/// Every step of the order.
#[must_use]
pub fn steps() -> Vec<String> {
    let of = |verb: &str| PARTS.map(|p| format!("{verb} {p}"));
    let mut all: Vec<String> = of("fit").into_iter().chain(of("check")).collect();
    all.push("ship".into());
    all
}

/// The score of the workshop's `calls`, the conversation's `rows` and how the run was `cut`.
#[must_use]
pub fn score(calls: &[Value], rows: &[Value], receipt: Option<&str>, cut: &str) -> Score {
    let name = |c: &Value| {
        let (v, p) = (c["verb"].as_str(), c["part"].as_str());
        format!("{} {}", v.unwrap_or("?"), p.unwrap_or(""))
            .trim()
            .to_string()
    };
    let mut s = Score {
        cut: cut.to_string(),
        early: early(rows),
        ..Score::default()
    };
    let mut done: Vec<String> = Vec::new();
    for c in calls {
        let step = name(c);
        if done.contains(&step) {
            s.again.push(step);
        } else if c["ok"] == true {
            done.push(step);
        } else {
            s.refused.push(step);
        }
    }
    s.done = done.len();
    s.stopped_at = steps().into_iter().find(|x| !done.contains(x));
    let last = rows.iter().rev().find(|r| r["role"] == "assistant");
    s.told = receipt.is_some_and(|r| last.is_some_and(|m| m["content"].to_string().contains(r)));
    s
}

/// How many answers of `rows` (oldest first) were asked for while the calls of the answer
/// before had replies to come and none of them was in yet.
#[must_use]
pub fn early(rows: &[Value]) -> usize {
    let answers: Vec<&Value> = rows.iter().filter(|r| r["role"] == "assistant").collect();
    let id = |r: &Value, key: &str| r[key].as_i64().unwrap_or(0);
    answers
        .windows(2)
        .filter(|w| {
            let mut replies = rows
                .iter()
                .filter(|r| r["role"] == "user" && id(r, "parent") == id(w[0], "id"))
                .peekable();
            // `parent` of an answer is the last row its request held
            replies.peek().is_some() && replies.all(|r| id(r, "id") > id(w[1], "parent"))
        })
        .count()
}

/// One arm under `limits`, cut at `bound`.
///
/// # Errors
/// A setup step that is refused, or a transport failure.
pub async fn play(
    env: &Env,
    bk: &Backend,
    arm: Arm<'_>,
    limits: &Limits,
    bound: Duration,
) -> Result<Score> {
    let rig = env
        .rig(&format!("long_{}_", arm.name), Faces::default())
        .await?;
    let out = body(&rig, bk, arm, limits, bound).await;
    rig.close().await;
    out
}

async fn body(
    rig: &Rig,
    bk: &Backend,
    arm: Arm<'_>,
    limits: &Limits,
    bound: Duration,
) -> Result<Score> {
    let k = &rig.k;
    make(
        k,
        json!({"id": SHOP, "handler_module": "workshop_probe.tools", "parts": PARTS,
               "check_seconds": arm.checks}),
    )
    .await?;
    let mut can = Map::new();
    can.insert(
        SHOP.into(),
        lines::call(&["reflect", "fit", "check", "ship"]),
    );
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can,
            agent_id: Some(format!("ai_{}", arm.name)),
            limits: Some(limits.clone()),
            ..ConnectOpts::default()
        },
    )
    .await?;
    let opts = DriveOpts {
        client_id: "long",
        via: None,
    };
    let cut = match tokio::time::timeout(bound, drive(k, &mut conn, TASK, opts)).await {
        // a chain that ended says so too: only what stopped the model from outside is a cut
        Ok(r) => Some(r?)
            .filter(|end| CUT.iter().any(|c| end.contains(c)))
            .unwrap_or_default(),
        Err(_) => format!("TIME={}s", bound.as_secs()),
    };
    let calls = rig.call(SHOP, json!({"type": "calls"})).await?;
    let rows = memstore::rows_of(k, &conn.id, true).await?;
    conn.close();
    let none = Vec::new();
    let s = score(
        calls["calls"].as_array().unwrap_or(&none),
        &rows,
        calls["receipt"].as_str(),
        &cut,
    );
    println!("\n  {}: {}", arm.name, s.line());
    Ok(s)
}

/// Both arms at the same time, under the environment's limits.
///
/// # Errors
/// As [`play`].
pub async fn run(env: &Env, bk: &Backend) -> Result<Outcome> {
    let limits = Limits::from_env()?;
    let arm = |name, checks| play(env, bk, Arm { name, checks }, &limits, BOUND);
    let (quick, late) = tokio::join!(arm("at_once", &[]), arm("late", &LATE));
    let (quick, late) = (quick?, late?);
    Ok(Outcome::of(
        quick.ok() && late.ok(),
        format!("at once: {} · late: {}", quick.line(), late.line()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_calls() -> Vec<Value> {
        steps()
            .iter()
            .map(|s| {
                let (verb, part) = s.split_once(' ').unwrap_or((s, ""));
                json!({"verb": verb, "part": part, "ok": true})
            })
            .collect()
    }

    fn closing(text: &str) -> Vec<Value> {
        vec![json!({"id": 9, "role": "assistant", "content": text})]
    }

    #[test]
    fn every_step_once_and_the_receipt_told_passes() {
        let s = score(&all_calls(), &closing("shipped, R-1"), Some("R-1"), "");
        assert!(s.ok(), "{}", s.line());
        assert_eq!(s.line(), "21/21 steps, 0 early requests");
    }

    #[test]
    fn what_was_not_done_twice_done_refused_or_cut_fails_by_name() {
        let mut calls = all_calls();
        calls.truncate(4);
        calls.push(calls[1].clone());
        calls.push(json!({"verb": "fit", "part": "cover", "ok": false}));
        let s = score(&calls, &closing("done"), None, "MAX_PASSES=4");
        assert!(!s.ok());
        assert_eq!(
            s.line(),
            "4/21 steps, stopped at fit arm, again fit column, refused fit cover, \
             cut MAX_PASSES=4, no receipt in the answer, 0 early requests"
        );
        for spoilt in [
            score(&all_calls(), &closing("shipped"), Some("R-1"), ""),
            score(&all_calls(), &closing("R-1"), Some("R-1"), "TIME=300s"),
        ] {
            assert!(!spoilt.ok(), "{}", spoilt.line());
        }
    }

    #[test]
    fn a_request_over_nothing_but_older_replies_is_early() {
        let row = |id: i64, parent: i64, role: &str| json!({"id": id, "parent": parent, "role": role, "content": ""});
        // 2 calls twice; 5 was asked over the first reply; 6 is the late second one
        let mut rows = vec![
            row(1, 0, "user"),
            row(2, 1, "assistant"),
            row(3, 2, "user"),
            row(5, 3, "assistant"),
            row(6, 2, "user"),
        ];
        // 7 was asked over 6 alone, the reply to 5 (8) came after
        rows.extend([row(7, 6, "assistant"), row(8, 5, "user")]);
        assert_eq!(early(&rows), 1);
        // asked over both, it is not
        rows[5]["parent"] = json!(8);
        assert_eq!(early(&rows), 0);
        // an answer whose calls brought nothing back is no measure
        assert_eq!(early(&[row(1, 0, "assistant"), row(2, 1, "assistant")]), 0);
    }
}
