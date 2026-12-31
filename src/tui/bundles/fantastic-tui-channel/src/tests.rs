use super::*;
use fantastic_kernel::{Agent, Item};

fantastic_kernel::stand_in_verbs!(probe_verbs { Echo "echo" {}, Other "other" {} });

/// A probe that answers with who called it: the origin of its dispatch.
struct Probe;

#[async_trait]
impl Handler for Probe {
    type Call = probe_verbs::Call;

    fn name(&self) -> &str {
        "probe.tools"
    }

    fn man(&self) -> &'static str {
        "A test probe."
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        probe_verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }

    async fn handle(
        &self,
        _id: &AgentId,
        _call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let from = fantastic_kernel::current_origin().map(|o| o.as_str().to_string());
        Ok(Some(json!({"from": from})))
    }
}

/// A kernel: the root, the probe, and the channel `tui` holding one line, `echo` on the probe.
fn world() -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, TuiChannelBundle);
    kernel.bundles.register("probe.tools", Probe);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("root"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    for (id, module) in [("probe", "probe.tools"), ("tui", HANDLER_MODULE)] {
        fantastic_kernel::test_support::adopt(
            &kernel,
            Agent::new(
                AgentId::from(id),
                Some(module.to_string()),
                Some(AgentId::from("root")),
                Map::new(),
                std::path::PathBuf::new(),
                false,
            ),
        );
    }
    fantastic_kernel::test_support::grant(&kernel, "tui", "probe", json!({"call": ["echo"]}));
    kernel
}

/// The operator hands `payload` for `target` in to the channel: the hand-in's settle.
async fn hand(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Outcome {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("tui"), hand_in(target, payload))],
    )
    .await
    .remove(0)
}

#[tokio::test]
async fn a_handed_in_call_reaches_its_target_from_the_channel() {
    let kernel = world();
    let out = hand(&kernel, "probe", json!({"type": "echo"})).await;
    assert_eq!(out.status, Status::Completed, "{:?}", out.result);
    assert_eq!(out.result, json!({"from": "tui"}));
}

#[tokio::test]
async fn a_call_outside_the_channels_lines_is_refused() {
    let kernel = world();
    let out = hand(&kernel, "probe", json!({"type": "other"})).await;
    assert_eq!(out.status, Status::Errored, "{:?}", out.result);
    assert!(
        fantastic_kernel::is_refused(&out.result),
        "{:?}",
        out.result
    );
}

#[test]
fn renderer_is_declared() {
    let src = Handler::renderer(&TuiChannelBundle, &Map::new()).expect("a renderer");
    assert!(src.contains("export const mount = (ctx) =>"), "{src}");
    assert!(src.contains("channelShape"), "{src}");
}
