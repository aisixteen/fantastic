//! WHO IS WAITING ON THE HUMAN: a query over the rows the store holds.
//!
//! PURE. No clock, no I/O, recomputed from the rows each time it is asked. Every link is
//! read back out of rows the kernel already wrote (the `re` in a vouched header); nothing is
//! parked anywhere, and the kernel is not asked to keep a thread.

use std::collections::HashSet;

use crate::kern::model::{AgentId, RowId};
use crate::store::Store;
use crate::tags;

/// A message addressed to this agent that nobody has answered — the whole of
/// "waiting on you", derived rather than tracked.
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub row: RowId,
    pub from: AgentId,
    pub head: String,
    pub ts: f64,
}

/// Open questions for `agent`: rows that arrived from someone else and have no
/// answer pointing back at them. The HUMAN's own messages are never questions
/// to the human: a line you typed to an agent is waiting on that agent, not on
/// you (measured: every message typed to `ai` showed as `✉ asks you`).
///
/// Nothing is parked anywhere — an `inquiry` settles the moment it is sent, and
/// the question is just a row. So "who is waiting on me" is a QUERY, and this
/// is it.
pub fn waiting_for(store: &Store, agent: &AgentId, human: &str) -> Vec<Waiting> {
    // Every `re` anyone has written, across every agent we have read.
    let answered: HashSet<RowId> = store
        .rows
        .values()
        .filter_map(|r| r.content.as_deref())
        .filter_map(tags::vouched)
        .filter_map(|v| v.re)
        .collect();
    store
        .conversation(agent)
        .filter_map(|r| {
            let content = r.content.as_deref()?;
            let v = tags::vouched(content)?;
            if &v.from == agent || v.from == human || answered.contains(&r.id) {
                return None;
            }
            // A monitor's delivery tells; it asks nothing.
            if tags::monitor(content).is_some() {
                return None;
            }
            Some(Waiting {
                row: r.id,
                from: v.from,
                head: tags::head_of(content),
                ts: r.ts,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kern::model::Row;
    use serde_json::json;

    fn row(v: serde_json::Value) -> Row {
        serde_json::from_value(v).unwrap()
    }
    fn ai() -> AgentId {
        "ai".to_string()
    }
    fn store_of(rows: Vec<serde_json::Value>) -> Store {
        let mut s = Store::default();
        s.apply_full(&ai(), rows.into_iter().map(row).collect());
        s
    }

    #[test]
    fn a_monitor_delivery_is_not_a_question() {
        let s = store_of(vec![
            json!({"id":1,"agent":"ai","role":"user",
                   "content":"[from runner]\n[monitor 787 · job 514 · from your call 783 · \"w5\"]\nFATAL w5: loss diverged"}),
            json!({"id":2,"agent":"ai","role":"user",
                   "content":"[from solver]\nwhich port?"}),
        ]);
        let w = waiting_for(&s, &ai(), crate::env::HUMAN);
        assert_eq!(w.iter().map(|w| w.row).collect::<Vec<_>>(), vec![2], "a delivery asks nothing");
    }

    #[test]
    fn waiting_is_derived_from_the_rows() {
        let s = store_of(vec![
            json!({"id":1,"agent":"ai","content":"[from other · msg 1]\nwhich port?"}),
        ]);
        let w = waiting_for(&s, &ai(), crate::env::HUMAN);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].from, "other");
        assert_eq!(w[0].head, "which port?");
    }

    #[test]
    fn the_humans_own_message_is_not_a_question_to_the_human() {
        let s = store_of(vec![
            json!({"id":1,"agent":"ai","content":"[from user · to ai]\nscan it"}),
        ]);
        assert!(waiting_for(&s, &ai(), crate::env::HUMAN).is_empty());
    }

    #[test]
    fn an_answered_message_is_no_longer_waiting() {
        let mut s = store_of(vec![
            json!({"id":1,"agent":"ai","content":"[from other · msg 1]\nwhich port?"}),
        ]);
        // The answer lives in the ASKER's conversation and points back with `re`.
        s.apply_full(
            &"other".to_string(),
            vec![row(
                json!({"id":2,"agent":"other","content":"[from ai · re 1]\n8080"}),
            )],
        );
        assert!(waiting_for(&s, &ai(), crate::env::HUMAN).is_empty());
    }
}
