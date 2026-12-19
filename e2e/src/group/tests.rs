//! Units of the group runner (#925), on a fake world: no host, no browser.

use super::*;
use std::cell::RefCell;

thread_local! {
    /// What the steps did, in order (`launch l1`, `reset A`, `play A`).
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn log(s: String) {
    LOG.with(|l| l.borrow_mut().push(s));
}

fn take() -> Vec<String> {
    LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

/// The fake world: what a launch gives, and the agents a case leaves behind.
struct World {
    launch: String,
    agents: Vec<String>,
}

fn launch(state: &str) -> Fut<'_, World> {
    Box::pin(async move {
        log(format!("launch {state}"));
        if state == "broken" {
            return Err("the host never served".into());
        }
        Ok(World {
            launch: state.to_string(),
            agents: Vec::new(),
        })
    })
}

/// The reset by calls: every agent a case made is deleted.
fn reset<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        log(format!("reset {}", c.id));
        if c.id == "rbad" {
            return Err("delete_agent answered no".into());
        }
        w.agents.clear();
        Ok(())
    })
}

/// The end of a launch: nothing to stop.
fn end(_: World) -> Fut<'static, ()> {
    Box::pin(async { Ok(()) })
}

/// No reset: what a group would be without one.
fn no_reset<'a>(_: &'a mut World, _: &'a Case) -> Fut<'a, ()> {
    Box::pin(async { Ok(()) })
}

/// Each case expects the world its reset gives (no agents), then makes one agent.
fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        log(format!("play {} on {}", c.id, w.launch));
        if !w.agents.is_empty() {
            return Err(format!("the canvas still holds {:?}", w.agents).into());
        }
        match c.id.as_str() {
            "bad" => return Err("the frame never drew".into()),
            "slow" => std::future::pending::<()>().await,
            _ => {}
        }
        w.agents.push(format!("{}_chat", c.id));
        Ok(())
    })
}

fn cases(spec: &[(&str, &str)]) -> Vec<Case> {
    spec.iter().map(|(id, l)| Case::new(id, l, 5.0)).collect()
}

fn ids(v: &[Case]) -> Vec<&str> {
    v.iter().map(|c| c.id.as_str()).collect()
}

#[test]
fn cases_with_one_launch_state_share_one_launch_in_the_order_first_named() {
    let got = launches(&cases(&[
        ("A", "l1"),
        ("B", "l2"),
        ("C", "l1"),
        ("D", "l1"),
    ]));
    let got: Vec<(&str, Vec<&str>)> = got.iter().map(|(l, v)| (l.as_str(), ids(v))).collect();
    assert_eq!(got, vec![("l1", vec!["A", "C", "D"]), ("l2", vec!["B"])]);
}

#[tokio::test]
async fn a_group_launches_once_per_launch_state_and_resets_each_case_by_calls() {
    take();
    let out = run(
        &cases(&[("A", "l1"), ("B", "l2"), ("C", "l1")]),
        launch,
        reset,
        play,
        end,
    )
    .await;
    assert!(out.iter().all(|o| o.ok), "{out:?}");
    assert_eq!(
        take(),
        [
            "launch l1",
            "reset A",
            "play A on l1",
            "reset C",
            "play C on l1",
            "launch l2",
            "reset B",
            "play B on l2"
        ]
    );
}

/// The negative control of the reset: the same group with a reset that does nothing fails its
/// second case on the first one's leftovers, and the note names that case.
#[tokio::test]
async fn without_the_reset_a_case_meets_the_last_ones_leftovers() {
    let out = run(
        &cases(&[("A", "l1"), ("C", "l1")]),
        launch,
        no_reset,
        play,
        end,
    )
    .await;
    assert_eq!(
        out[0],
        Outcome {
            id: "A".into(),
            ok: true,
            note: "A: passed".into()
        }
    );
    assert_eq!(out[1].note, "C: the canvas still holds [\"A_chat\"]");
    take();
}

#[tokio::test]
async fn one_failure_does_not_hide_the_others_and_every_note_starts_with_its_case() {
    let mut cs = cases(&[
        ("A", "l1"),
        ("bad", "l1"),
        ("rbad", "l1"),
        ("slow", "l1"),
        ("Z", "l1"),
    ]);
    cs[3].budget = Duration::from_millis(50);
    let out = run(&cs, launch, reset, play, end).await;
    let notes: Vec<&str> = out.iter().map(|o| o.note.as_str()).collect();
    assert_eq!(
        &notes[..3],
        [
            "A: passed",
            "bad: the frame never drew",
            "rbad: the reset failed: delete_agent answered no"
        ]
    );
    assert!(
        notes[3].starts_with("slow: no result within its 0.1 s budget"),
        "{}",
        notes[3]
    );
    assert_eq!(notes[4], "Z: passed");
    let (ok, note) = verdict(&out);
    assert!(!ok);
    assert_eq!(note.lines().next(), Some("2 of 5 cases passed"));
    assert_eq!(
        note.lines()
            .skip(1)
            .map(|l| l.split(':').next().unwrap())
            .collect::<Vec<_>>(),
        ["bad", "rbad", "slow"]
    );
    take();
}

#[tokio::test]
async fn a_failed_launch_fails_its_cases_and_the_other_launches_still_run() {
    let out = run(
        &cases(&[("A", "broken"), ("B", "l2"), ("C", "broken")]),
        launch,
        reset,
        play,
        end,
    )
    .await;
    let notes: Vec<&str> = out.iter().map(|o| o.note.as_str()).collect();
    assert_eq!(
        notes,
        [
            "A: the launch `broken` failed: the host never served",
            "C: the launch `broken` failed: the host never served",
            "B: passed"
        ]
    );
    assert_eq!(
        take(),
        ["launch broken", "launch l2", "reset B", "play B on l2"]
    );
}

#[test]
fn a_group_with_no_case_fails() {
    assert_eq!(verdict(&[]), (false, "the group ran no case".to_string()));
    assert_eq!(
        verdict(&[Outcome::pass("A")]),
        (true, "1 of 1 cases passed".to_string())
    );
}

#[test]
fn an_id_filter_keeps_group_order_and_refuses_an_id_the_group_lacks() {
    let cs = cases(&[("A", "l1"), ("B", "l2"), ("C", "l1")]);
    assert_eq!(ids(&pick(&cs, &[]).unwrap()), ["A", "B", "C"]);
    assert_eq!(
        ids(&pick(&cs, &["C".into(), "A".into()]).unwrap()),
        ["A", "C"]
    );
    let e = pick(&cs, &["C".into(), "Q".into()])
        .unwrap_err()
        .to_string();
    assert_eq!(e, "no case Q in this group (it has A, B, C)");
}

#[test]
fn a_big_group_splits_into_balanced_parts_per_launch_state() {
    let cs: Vec<Case> = (1..=7)
        .map(|i| Case::new(&format!("S{i}"), "l1", 5.0))
        .chain([Case::new("T1", "l2", 5.0)])
        .collect();
    let sizes = |v: &[Vec<Case>]| v.iter().map(Vec::len).collect::<Vec<_>>();
    let parts = split(&cs, 3);
    assert_eq!(sizes(&parts), [3, 2, 2, 1]);
    assert_eq!(ids(&parts[0]), ["S1", "S2", "S3"]);
    assert_eq!(ids(&parts[3]), ["T1"]);
    assert_eq!(sizes(&split(&cs, 10)), [7, 1]);
    assert_eq!(sizes(&split(&cs, 1)), [1; 8]);
}
