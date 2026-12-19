//! ONE LAUNCH PER GROUP (#925): a group (one screen or one flow) launches its world once and
//! loops over its cases, each reset through calls (and the debug page hook) instead of a relaunch.
//!
//! * A [`Case`] is one scenario of the group: its id, the LAUNCH STATE it needs (a blueprint, a
//!   fresh state folder: anything a reset by calls cannot give) and its own time budget.
//! * [`run`] launches once per launch state ([`launches`]: cases with the same launch state share one
//!   launch, in the order they were first named), and for each case runs `reset` then `play`
//!   under the case's budget. A failing, erroring or over-budget case is that case's fail only:
//!   the next case still runs, so one failure does not hide the others.
//! * Every failure note starts with the case id ([`Outcome::note`]); [`verdict`] folds the
//!   outcomes into the group's one pass or fail, every failure on its own line.
//! * [`pick`] narrows a group to the ids it is given, and refuses an id the group does not have,
//!   naming the ones it has. `--id <case>` picks the test whose `test.yaml` lists that case under
//!   `cases:` (config); no env var or flag carries the case ids to the probe.
//! * [`split`] cuts a big group into balanced parts, each its own launch: groups are the unit of
//!   parallelism.
//!
//! No sleeps: the budget is a `tokio::time::timeout` on the case's own future.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

/// A boxed future borrowing what it runs on.
pub type Fut<'a, T> = Pin<Box<dyn Future<Output = crate::Result<T>> + Send + 'a>>;
/// A reset or a play: one step of a case on the group's world `S`.
pub type Step<S> = for<'a> fn(&'a mut S, &'a Case) -> Fut<'a, ()>;
/// A launch: the group's world for a launch state.
pub type Launch<S> = for<'a> fn(&'a str) -> Fut<'a, S>;
/// The end of a launch: the world is stopped when its cases are done.
pub type End<S> = fn(S) -> Fut<'static, ()>;

/// One case of a group.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    /// Its id (`S01`): the first word of every note about it.
    pub id: String,
    /// The launch state it needs; cases with the same one share a launch.
    pub launch: String,
    /// Its own time budget, the reset and the play together.
    pub budget: Duration,
}

impl Case {
    /// A case of launch state `launch` with a budget of `secs` s.
    #[must_use]
    pub fn new(id: &str, launch: &str, secs: f64) -> Self {
        Self {
            id: id.to_string(),
            launch: launch.to_string(),
            budget: Duration::from_secs_f64(secs),
        }
    }
}

/// One case's result.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The case id.
    pub id: String,
    /// It passed.
    pub ok: bool,
    /// `<id>: passed`, or `<id>: <why it failed>`.
    pub note: String,
}

impl Outcome {
    fn pass(id: &str) -> Self {
        Self {
            id: id.to_string(),
            ok: true,
            note: format!("{id}: passed"),
        }
    }

    fn fail(id: &str, why: &str) -> Self {
        Self {
            id: id.to_string(),
            ok: false,
            note: format!("{id}: {why}"),
        }
    }
}

/// The launch states of `cases` in the order they are first named, each with its cases in
/// their order: one launch each.
#[must_use]
pub fn launches(cases: &[Case]) -> Vec<(String, Vec<Case>)> {
    let mut out: Vec<(String, Vec<Case>)> = Vec::new();
    for c in cases {
        match out.iter_mut().find(|(l, _)| *l == c.launch) {
            Some((_, v)) => v.push(c.clone()),
            None => out.push((c.launch.clone(), vec![c.clone()])),
        }
    }
    out
}

/// The cases of `cases` that `want` names, in group order; all of them when `want` is empty.
///
/// # Errors
/// An id in `want` that no case has, with the ids the group has.
pub fn pick(cases: &[Case], want: &[String]) -> crate::Result<Vec<Case>> {
    if want.is_empty() {
        return Ok(cases.to_vec());
    }
    let unknown: Vec<&str> = want
        .iter()
        .filter(|w| !cases.iter().any(|c| &c.id == *w))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        let have: Vec<&str> = cases.iter().map(|c| c.id.as_str()).collect();
        return Err(format!(
            "no case {} in this group (it has {})",
            unknown.join(", "),
            have.join(", ")
        )
        .into());
    }
    Ok(cases
        .iter()
        .filter(|c| want.contains(&c.id))
        .cloned()
        .collect())
}

/// `cases` cut into balanced parts of at most `max` cases each, per launch state: a launch state
/// with `n` cases becomes `ceil(n / max)` parts whose sizes differ by at most one.
///
/// # Panics
/// `max` is 0.
#[must_use]
pub fn split(cases: &[Case], max: usize) -> Vec<Vec<Case>> {
    assert!(max > 0, "a part holds at least one case");
    let mut out = Vec::new();
    for (_, v) in launches(cases) {
        let parts = v.len().div_ceil(max);
        let (base, extra) = (v.len() / parts, v.len() % parts);
        let mut it = v.into_iter();
        for i in 0..parts {
            out.push(it.by_ref().take(base + usize::from(i < extra)).collect());
        }
    }
    out
}

/// Run `cases`: one `launch` per launch state ([`launches`]), then for each case `reset` and
/// `play` under its budget, then `end` on the world. Each case is its own pass or fail; a failed launch fails every case
/// of that launch state and the others still run.
pub async fn run<S: Send>(
    cases: &[Case],
    launch: Launch<S>,
    reset: Step<S>,
    play: Step<S>,
    end: End<S>,
) -> Vec<Outcome> {
    let mut out = Vec::new();
    for (state, group) in launches(cases) {
        let mut world =
            match launch(&state).await {
                Ok(w) => w,
                Err(e) => {
                    out.extend(group.iter().map(|c| {
                        Outcome::fail(&c.id, &format!("the launch `{state}` failed: {e}"))
                    }));
                    continue;
                }
            };
        for c in &group {
            out.push(one(&mut world, c, reset, play).await);
        }
        if let Err(e) = end(world).await {
            out.push(Outcome::fail(
                &group[0].id,
                &format!("the launch `{state}` did not end: {e}"),
            ));
        }
    }
    out
}

/// One case on a launched world: its reset, then its play, both inside its budget.
pub async fn one<S: Send>(world: &mut S, c: &Case, reset: Step<S>, play: Step<S>) -> Outcome {
    let began = Instant::now();
    let both = async {
        reset(world, c)
            .await
            .map_err(|e| format!("the reset failed: {e}"))?;
        play(world, c).await.map_err(|e| e.to_string())
    };
    match tokio::time::timeout(c.budget, both).await {
        Ok(Ok(())) => Outcome::pass(&c.id),
        Ok(Err(why)) => Outcome::fail(&c.id, &why),
        Err(_) => Outcome::fail(
            &c.id,
            &format!(
                "no result within its {:.1} s budget (stopped after {:.1} s)",
                c.budget.as_secs_f64(),
                began.elapsed().as_secs_f64()
            ),
        ),
    }
}

/// The group's one verdict: `(ok, note)`, the note `<passed> of <n> cases passed` and then every
/// failure note on its own line. A group with no case fails: it proved nothing.
#[must_use]
pub fn verdict(outcomes: &[Outcome]) -> (bool, String) {
    if outcomes.is_empty() {
        return (false, "the group ran no case".to_string());
    }
    let passed = outcomes.iter().filter(|o| o.ok).count();
    let mut note = format!("{passed} of {} cases passed", outcomes.len());
    for o in outcomes.iter().filter(|o| !o.ok) {
        note.push('\n');
        note.push_str(&o.note);
    }
    (passed == outcomes.len(), note)
}

#[cfg(test)]
mod tests;
