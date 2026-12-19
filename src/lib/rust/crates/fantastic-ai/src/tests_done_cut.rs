//! THE END OF AN ANSWER (#947): the provider reads its stream a block at a time (#1192) and
//! drops it at the answer's first `done`; the reply's text ends with that `done`.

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
    assert_eq!(r["text"], json!(head.trim_end()), "{r}");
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
