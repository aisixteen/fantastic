//! #1357: WHAT A READ OF A LONG CHAT TAKES. A page (`history`, `rows`) and a pass take memory by
//! what they answer or send, not by how long the chat is: they go through the rows the head
//! holds, and copy the ones they show. A copy of the whole chat per read stays with the thread
//! that made it, and a server with many threads ends up holding many copies.

use super::tests_kernel_store_mem::{counted, standing_kb, taken_kb};
use super::*;
use fantastic_kernel::test_support::{as_agent, send_settled};

const ROWS: usize = 3_000;
/// The rows after the fold: what a pass sends.
const TAIL: usize = 20;

/// Rows of a chat, each with a text and what a pass leaves in the row's `attributes`.
fn long_chat() -> Vec<Value> {
    let part = |k: usize| json!({"kind": "text", "at": k, "len": 12 * k, "ms": 4 * k, "id": k});
    (0..ROWS)
        .map(|i| {
            json!({
                "role": if i % 2 == 0 { "user" } else { "assistant" },
                "content": format!("row {i} {}", "word and word ".repeat(165)),
                "attributes": {"ts": 1.5, "parts": (0..12).map(part).collect::<Vec<_>>()},
            })
        })
        .collect()
}

#[test]
fn a_read_of_a_long_chat_takes_by_what_it_shows() {
    counted(2, async {
        let tmp = TempDir::new().unwrap();
        let (kernel, chat) = mk_kernel(&tmp, "long").await;
        let _script = script(&chat, vec![pass("finished"), pass("finished")], Duration::ZERO);
        let rows = long_chat();
        let ids = as_agent(
            chat.clone(),
            crate::memory::save_history(&chat, &kernel, &rows),
        )
        .await
        .expect("stored");
        let before = taken_kb();
        drop(rows.clone());
        let whole = taken_kb() - before;
        let ask = |payload: Value| {
            let (kernel, chat) = (Arc::clone(&kernel), chat.clone());
            async move {
                let sent = send_settled(&kernel, vec![Item::new(chat, payload)]);
                let out = settled(&kernel, sent).await.remove(0).result;
                assert!(out.get("error").is_none(), "{out}");
                kernel.flush_executions().await;
                out
            }
        };
        // a chat past its window: all but its newest rows are folded
        let to = ids[ROWS - TAIL - 1];
        ask(json!({"type": "context_fold", "from": ids[0], "to": to, "summary": "s"})).await;
        let reads = [
            json!({"type": "history", "limit": 20}),
            json!({"type": "history", "limit": 20, "before": ids[ROWS / 2]}),
            json!({"type": "rows", "after": to, "limit": 20}),
            json!({"type": "send", "client_id": "cli", "text": "go"}),
        ];
        // the first of each fills what the chat keeps of it (its system block, the head)
        for r in &reads {
            ask(r.clone()).await;
        }
        let stands = standing_kb().await;
        for r in &reads {
            let before = taken_kb();
            ask(r.clone()).await;
            let took = taken_kb() - before;
            assert!(
                took < whole / 4,
                "{r} took {took} KiB of a chat of {whole} KiB"
            );
        }
        let more = standing_kb().await - stands;
        assert!(more < whole / 4, "{more} KiB stay of a chat of {whole} KiB");
    });
}
