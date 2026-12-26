//! TEST ONLY: an agent that answers each verb with the reply the test wrote for it, and
//! hands the test every call it got. A flow that refuses, or stops half way, is then driven
//! by what the agent it calls says.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use fantastic_host::{ClientCfg, Host};
use fantastic_kernel::{Agent, AgentId, Kernel};

/// The stand-in: `replies` by verb (`{}` for one it does not name).
pub(crate) struct Scripted {
    replies: Value,
    asked: mpsc::UnboundedSender<(String, Value)>,
}

/// The calls a [`Scripted`] got, in order: the agent called and the payload. It ends when
/// the kernel that holds the stand-in is gone, so when every flow on it ended.
pub(crate) struct Asked(mpsc::UnboundedReceiver<(String, Value)>);

impl Asked {
    /// Every call made until the last flow ended: the test has dropped its own [`Host`].
    pub(crate) async fn all(mut self) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let read = async {
            while let Some(c) = self.0.recv().await {
                out.push(c);
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), read)
            .await
            .expect("every flow ended (hang guard)");
        out
    }

    /// The calls made so far whose verb is not `reflect`, by verb.
    pub(crate) fn verbs(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.0.try_recv().ok())
            .filter_map(|(_, p)| p["type"].as_str().map(str::to_string))
            .filter(|v| v != "reflect")
            .collect()
    }

    /// The next call of `verb`, already made.
    pub(crate) fn of(&mut self, verb: &str) -> Value {
        std::iter::from_fn(|| self.0.try_recv().ok())
            .map(|(_, p)| p)
            .find(|p| p["type"] == verb)
            .unwrap_or_else(|| panic!("no `{verb}` was called"))
    }
}

impl Scripted {
    pub(crate) fn new(replies: Value) -> (Self, Asked) {
        let (asked, rx) = mpsc::unbounded_channel();
        (Self { replies, asked }, Asked(rx))
    }
}

fantastic_kernel::stand_in_verbs!(scripted_verbs {
    Status "status" {},
    Output "output" { job_id: i64 },
    Start "start" { command: Option<String>, args: Option<Vec<String>>, pty: Option<serde_json::Value> },
    Read "read" { path: String },
    Write "write" { path: String, bytes: String },
    SetCanvas "set_canvas" { url: String },
});

#[async_trait::async_trait]
impl fantastic_kernel::bundle::Handler for Scripted {
    type Call = scripted_verbs::Call;

    fn name(&self) -> &str {
        "scripted"
    }

    fn man(&self) -> &'static str {
        "A test stand-in that answers as the test wrote."
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        scripted_verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }

    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
        let p = call.payload();
        let reply = p["type"].as_str().and_then(|v| self.replies.get(v));
        let reply = reply.cloned().unwrap_or_else(|| json!({}));
        let _ = self.asked.send((id.0.clone(), p));
        Ok(Some(reply))
    }
}

/// A host whose root `kernel` holds the fields `root` and `agents` (id, bundle, fields) as
/// its children; `stand_ins` answer for their bundles.
pub(crate) fn host(
    tag: &str,
    root: Value,
    agents: &[(&str, &str, Value)],
    stand_ins: Vec<(&str, Scripted)>,
) -> (Host, PathBuf) {
    let dir = std::env::temp_dir().join(format!("fc-scripted-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: dir.join(".fantastic"),
        work_dir: dir.clone(),
    });
    kernel.bundles.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    kernel.bundles.register(
        fantastic_canvas::HANDLER_MODULE,
        fantastic_canvas::CanvasBundle,
    );
    for (bundle, s) in stand_ins {
        kernel.bundles.register(bundle, s);
    }
    let kernel = Arc::new(kernel);
    let agent = |id: &str, bundle: &str, parent: Option<&str>, fields: &Value| {
        Agent::new(
            AgentId::from(id),
            Some(bundle.to_string()),
            parent.map(AgentId::from),
            fields.as_object().cloned().unwrap_or_else(Map::new),
            dir.join(".fantastic"),
            false,
        )
    };
    let r = agent("kernel", fantastic_core::HANDLER_MODULE, None, &root);
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&r));
    kernel.set_root(r);
    for (id, bundle, fields) in agents {
        fantastic_kernel::test_support::register(
            &kernel,
            agent(id, bundle, Some("kernel"), fields),
        );
    }
    let h = Host {
        kernel,
        cfg: ClientCfg::here(),
        root: "kernel".to_string(),
    };
    (h, dir)
}
