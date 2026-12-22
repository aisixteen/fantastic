//! THE END OF AN ANSWER (#947): the provider reads its stream a block at a time (#1192) and
//! drops it at the answer's first `done`; what had arrived after it is told, never run.

use super::*;
use futures_util::StreamExt;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A pass that writes `answer` in chunks of `size` characters; `pulled` counts the chunks read.
struct Runaway {
    answer: String,
    size: usize,
    pulled: Arc<AtomicUsize>,
}

#[async_trait]
impl Provider for Runaway {
    async fn chat(&self, _m: &[Value], _x: Option<i64>) -> Result<ProviderStream, ProviderError> {
        let chars: Vec<char> = self.answer.chars().collect();
        let toks: Vec<String> = chars
            .chunks(self.size)
            .map(|c| c.iter().collect())
            .collect();
        let pulled = Arc::clone(&self.pulled);
        Ok(Box::pin(futures_util::stream::iter(toks).map(move |t| {
            pulled.fetch_add(1, Ordering::SeqCst);
            Ok(ProviderEvent::Token(t))
        })))
    }
    fn model(&self) -> String {
        "claude-sonnet-5-5".into()
    }
}

#[tokio::test]
async fn complete_stops_reading_after_a_whole_done() {
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |_| {}).await;
    let done = "{\"name\":\"done\",\"arguments\":{}}\n";
    let head = format!("Checked.\n{done}");
    let answer = format!("{head}{}", done.repeat(2000));
    let pulled = Arc::new(AtomicUsize::new(0));
    let total = answer.chars().count().div_ceil(8);
    let p: Arc<dyn Provider> = Arc::new(Runaway {
        answer,
        size: 8,
        pulled: Arc::clone(&pulled),
    });
    let a: crate::declared::Complete = serde_json::from_value(
        json!({"messages": [{"role": "user", "content": "hi"}], "rid": "r1"}),
    )
    .unwrap();
    let r = crate::remote_provider::complete(&AgentId::from("p"), &a, &kernel, p).await;
    let text = r["text"].as_str().unwrap();
    let decl = crate::model_format::of(crate::dialect::DEFAULT_ID);
    assert_eq!(
        crate::model_format::end::settle(text, decl).0,
        head.trim_end()
    );
    // more of the same `done` is nothing the model lost
    assert_eq!(crate::model_format::end::after_terminal(text, decl), None);
    let read = pulled.load(Ordering::SeqCst);
    // read a block at a time (#1192): dropped at the first block past the done
    let block = (crate::stream_watch::MIN_BLOCK + crate::model_format::end::HOLD + head.len())
        .div_ceil(8)
        + 1;
    assert!(
        read <= block && read < total,
        "the stream is dropped at the end: {read} of {total} chunks read (a block: {block})"
    );
}

/// A call written after the `done` is told, whatever its size: the stream is dropped inside it.
#[tokio::test]
async fn a_long_call_after_the_done_is_told_through_the_stream() {
    use crate::dialect::{written, DEFAULT_ID, XML_ID};
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |_| {}).await;
    for id in [DEFAULT_ID, XML_ID] {
        let head = format!("Checked.\n{}", written::done(id));
        let report = json!({"type": "send", "text": "the report ".repeat(400)});
        let p: Arc<dyn Provider> = Arc::new(Runaway {
            answer: format!("{head}\n{}\n", written::send(id, "lead", report)),
            size: 8,
            pulled: Arc::new(AtomicUsize::new(0)),
        });
        let a: crate::declared::Complete = serde_json::from_value(
            json!({"messages": [{"role": "user", "content": "hi"}], "rid": "r1", "call_form": id}),
        )
        .unwrap();
        let r = crate::remote_provider::complete(&AgentId::from("p"), &a, &kernel, p).await;
        let text = r["text"].as_str().unwrap();
        let decl = crate::model_format::of(id);
        assert_eq!(crate::model_format::end::settle(text, decl).0, head, "{id}");
        assert_eq!(
            crate::model_format::end::after_terminal(text, decl).as_deref(),
            Some("done"),
            "{id}: {text}"
        );
    }
}
