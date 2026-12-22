//! What the shell keeps of the kernel's execution rows, and nothing else.
//!
//! The kernel's own store holds the rows; this keeps what a panel DRAWS of them (the generic
//! panel's ROWS block: the count and the newest few), so it does not grow with the calls the
//! kernel makes. No view state either: no selection, no scroll, no pins. Those belong to the
//! panel, because they are the human's, not the kernel's.
//!
//! Rows are kept in DELIVERY ORDER, `Host::rows`' own sequence: oldest id first.

use std::collections::HashMap;

use fantastic_host::model::{AgentId, Row};

/// How many of an agent's newest rows a panel draws.
const DRAWN: usize = 3;

/// One agent's rows, as drawn.
#[derive(Debug, Default)]
pub struct Rows {
    /// How many were read.
    pub count: usize,
    /// The newest, oldest first.
    pub newest: Vec<Row>,
}

#[derive(Debug, Default)]
pub struct Store {
    rows: HashMap<AgentId, Rows>,
}

impl Store {
    /// A page read on from where the agent's last read ended: rows newer than all before.
    pub fn apply_page(&mut self, agent: &AgentId, rows: Vec<Row>) {
        let kept = self.rows.entry(agent.clone()).or_default();
        kept.count += rows.len();
        // Only the page's own newest go in: the buffer never grows to the size of the page.
        let older = rows.len().saturating_sub(DRAWN);
        kept.newest.extend(rows.into_iter().skip(older));
        let old = kept.newest.len().saturating_sub(DRAWN);
        kept.newest.drain(..old);
    }

    /// The agent's rows read whole: they replace what was kept.
    pub fn apply_full(&mut self, agent: &AgentId, rows: Vec<Row>) {
        self.rows.remove(agent);
        self.apply_page(agent, rows);
    }

    /// This agent's rows, if it was read.
    pub fn rows_of(&self, agent: &AgentId) -> Option<&Rows> {
        self.rows.get(agent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_adds_to_what_was_read_and_a_whole_read_replaces_it() {
        let page = |ids: std::ops::Range<i64>| -> Vec<Row> {
            ids.map(|id| serde_json::from_value(json!({"id": id, "agent": "ai"})).unwrap())
                .collect()
        };
        let a: AgentId = "ai".into();
        let mut s = Store::default();
        let kept = |s: &Store| {
            let r = s.rows_of(&a).expect("read");
            (r.count, r.newest.iter().map(|r| r.id).collect::<Vec<_>>())
        };
        assert!(s.rows_of(&a).is_none());
        s.apply_page(&a, page(1..3));
        assert_eq!(kept(&s), (2, vec![1, 2]));
        s.apply_page(&a, page(3..6));
        assert_eq!(kept(&s), (5, vec![3, 4, 5]));
        s.apply_page(&a, vec![]);
        assert_eq!(kept(&s), (5, vec![3, 4, 5]));
        s.apply_full(&a, page(5..7));
        assert_eq!(kept(&s), (2, vec![5, 6]));
        // #1328: a first read brings every row the kernel has; its buffer is not kept either.
        s.apply_full(&a, page(0..10_000));
        assert_eq!(kept(&s), (10_000, vec![9_997, 9_998, 9_999]));
        let held = s.rows_of(&a).expect("read").newest.capacity();
        assert!(held < 100, "room for {held} rows is held");
    }
}
