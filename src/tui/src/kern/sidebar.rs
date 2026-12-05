//! THE SIDEBAR's agent (`sidebar`, #871): the left column as a CONTAINER of its children — the
//! kernel list (`kernels`) beside the agent list (`agents`), each an agent of its own type with
//! its own views. It holds its children BY THE TREE (they sit under it, `blueprint.yaml` seeds
//! them), so it names no id. Left to right: the kernel list, then the agent list, then any other
//! child in the kernel's child order ([`rank`]); the kernel's child order alone is not the layout,
//! since a restart rebuilds it from the disk walk (alphabetical).
//!
//! On the web its `reflect` returns ONE html view: each child's own html view, side by side in
//! that order, asked of the child by its own `reflect` ([`compose`]); the calls are the children's
//! calls together. In the TUI the left pane draws it: each child by the renderer for its
//! `handler_module` (`ui/frame.rs`).

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "sidebar.tools";

/// A child's place, left to right: the kernel list, then the agent list, then the rest
/// (kernels | agents | content, #871). Sort by it with a stable sort.
#[must_use]
pub fn rank(handler_module: Option<&str>) -> u8 {
    match handler_module {
        Some(crate::kern::kernels::HANDLER_MODULE) => 0,
        Some(crate::kern::agents::HANDLER_MODULE) => 1,
        _ => 2,
    }
}

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text.
const MAN: &str = "The sidebar: the views of its children (the kernel list, then the agent list), side by side, as the one html view its `reflect` returns.";

/// The row the parts sit in: the first ones as wide as they draw, the last one takes the rest.
/// It comes AFTER the parts: a part's own `body` rule (it is a whole view alone) is overridden.
const FRAME: &str = "<style>html,body{height:100%;margin:0}body{display:flex;flex-direction:row}.part{flex:0 0 auto;min-width:0;min-height:0;display:flex;flex-direction:column}.part:last-of-type{flex:1 1 auto;overflow:hidden}</style>";

/// One child's html view: its id, its body, its calls.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub id: String,
    pub bytes: String,
    pub calls: Map<String, Value>,
}

/// The children's views as ONE: each body in its own `section` (side by side, in order), each of its scripts
/// in its own function scope (two parts declare the same names), and the calls of all of them
/// (one list per target, each verb once).
#[must_use]
pub fn compose(parts: &[Part]) -> (String, Value) {
    let mut html = String::new();
    let mut calls: Map<String, Value> = Map::new();
    for p in parts {
        let body = p.bytes.replace("<script>", "<script>(function () {\n").replace("</script>", "\n})();</script>");
        html.push_str(&format!("<section class=\"part\" data-agent=\"{}\">{body}</section>", p.id));
        for (target, verbs) in &p.calls {
            let have = calls.entry(target.clone()).or_insert_with(|| json!([]));
            let list = have.as_array_mut().expect("a verb list");
            for v in verbs.as_array().into_iter().flatten() {
                if !list.contains(v) {
                    list.push(v.clone());
                }
            }
        }
    }
    html.push_str(FRAME);
    (html, Value::Object(calls))
}

/// The child's html view in its `reflect` reply, if it has one.
fn part_of(id: &str, reply: &Value) -> Option<Part> {
    let view = reply.get("view")?;
    if view.get("kind").and_then(Value::as_str) != Some("html") {
        return None;
    }
    Some(Part {
        id: id.to_string(),
        bytes: view.get("bytes").and_then(Value::as_str)?.to_string(),
        calls: view.get("calls").and_then(Value::as_object).cloned().unwrap_or_default(),
    })
}

/// Ask each child in `left` for its view by its `reflect`, in order (one call settles, the next
/// starts); a child that refuses or has no html view is left out. `then` gets the parts.
fn ask_parts(kernel: Arc<Kernel>, mut left: std::vec::IntoIter<AgentId>, mut got: Vec<Part>, then: crate::kern::cps::Done<Vec<Part>>) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        let Some(child) = left.next() else { return then(got).await };
        let k = Arc::clone(&kernel);
        kernel
            .call_then(fantastic_kernel::Item::new(child.clone(), json!({"type": "reflect"})), move |out| async move {
                got.extend(part_of(child.as_str(), &out.result));
                ask_parts(k, left, got, then).await;
            })
            .await;
    })
}

/// The bundle.
pub struct SidebarBundle;

#[async_trait]
impl Handler for SidebarBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        verbs::dynamic_verbs(agent)
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    // The children's reflects are calls (#795): this one answers when the last settles (it
    // defers its settle). The kernel's own roster read of this agent is a bookkeeping run with
    // no settle to defer: it is answered at once, with no view (it takes the sentence only).
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let verbs::Call::Reflect(_) = call;
        let id = agent_id.as_str().to_string();
        let answer = move |view: Option<Value>| {
            let mut r = json!({"id": id, "handler_module": HANDLER_MODULE, "sentence": MAN});
            if let Some(v) = view {
                r["view"] = v;
            }
            r
        };
        let mut children = kernel.resolve_target(agent_id.as_str()).map(|a| a.child_ids()).unwrap_or_default();
        children.sort_by_key(|c| rank(kernel.resolve_target(c.as_str()).and_then(|a| a.handler_module.clone()).as_deref()));
        let (k, a2) = (Arc::clone(kernel), answer.clone());
        let reply = crate::kern::cps::reply_later(kernel, move |done| async move {
            ask_parts(k, children.into_iter(), Vec::new(), crate::kern::cps::done(move |parts: Vec<Part>| async move {
                let (bytes, calls) = compose(&parts);
                done(a2(Some(json!({"kind": "html", "bytes": bytes, "calls": calls})))).await;
            }))
            .await;
        })
        .await;
        Ok(Some(if fantastic_kernel::is_refused(&reply) { answer(None) } else { reply }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kern::host::Host;

    fn part(id: &str, bytes: &str, calls: Value) -> Part {
        Part { id: id.into(), bytes: bytes.into(), calls: calls.as_object().cloned().unwrap() }
    }

    #[test]
    fn the_parts_sit_one_under_the_other_each_script_in_its_own_scope_and_the_calls_join() {
        let (html, calls) = compose(&[
            part("kernels", "<nav id=\"k\"></nav><script>var st = 1;</script>", json!({"kernels": ["reflect", "watch"], "kernel": ["reflect"]})),
            part("agents", "<nav id=\"a\"></nav><script>var st = 2;</script>", json!({"agents": ["reflect", "watch"], "kernel": ["reflect"], "user": ["inquiries"]})),
        ]);
        let k = html.find("data-agent=\"kernels\"").expect("the kernel list's part");
        let a = html.find("data-agent=\"agents\"").expect("the agent list's part");
        assert!(k < a, "in the children's order");
        assert!(html.ends_with(FRAME), "the row's rules come last: they win over a part's own body rule");
        assert_eq!(html.matches("<script>(function () {\n").count(), 2, "{html}");
        assert_eq!(html.matches("\n})();</script>").count(), 2, "{html}");
        assert!(html.contains("<script>(function () {\nvar st = 1;\n})();</script>"), "{html}");
        assert_eq!(
            calls,
            json!({"kernels": ["reflect", "watch"], "kernel": ["reflect"], "agents": ["reflect", "watch"], "user": ["inquiries"]})
        );
        assert_eq!(compose(&[]), (FRAME.to_string(), json!({})), "no child: an empty column");
    }

    #[test]
    fn a_reply_with_no_html_view_is_no_part() {
        assert_eq!(part_of("x", &json!({"error": "no", "reason": "unhandled"})), None);
        assert_eq!(part_of("x", &json!({"view": {"kind": "file"}})), None);
        assert_eq!(
            part_of("x", &json!({"view": {"kind": "html", "bytes": "<p>", "calls": {"x": ["reflect"]}}})),
            Some(part("x", "<p>", json!({"x": ["reflect"]})))
        );
    }

    /// A root, `sidebar` under it, and its children `agents` then `kernels` (the disk walk's
    /// alphabetical order): the view still draws the kernel list first.
    fn world() -> (Arc<Kernel>, Host) {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, SidebarBundle);
        kernel.bundles.register(crate::kern::kernels::HANDLER_MODULE, crate::kern::kernels::KernelsBundle);
        kernel.bundles.register(crate::kern::agents::HANDLER_MODULE, crate::kern::agents::AgentsBundle);
        let kernel = Arc::new(kernel);
        let root = fantastic_kernel::Agent::new(AgentId::from("root"), None, None, Default::default(), std::path::PathBuf::new(), false);
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        for (id, hm, parent) in [
            ("sidebar", HANDLER_MODULE, "root"),
            ("agents", crate::kern::agents::HANDLER_MODULE, "sidebar"),
            ("kernels", crate::kern::kernels::HANDLER_MODULE, "sidebar"),
        ] {
            fantastic_kernel::test_support::adopt(&kernel, fantastic_kernel::Agent::new(
                AgentId::from(id),
                Some(hm.to_string()),
                Some(AgentId::from(parent)),
                Default::default(),
                std::path::PathBuf::new(),
                false,
            ));
        }
        let host = Host { kernel: Arc::clone(&kernel), cfg: crate::env::ClientCfg::here(), root: "root".to_string() };
        (kernel, host)
    }

    #[tokio::test]
    async fn reflect_is_its_childrens_views_in_order_with_their_calls() {
        let (_kernel, host) = world();
        let r = crate::kern::cps::op(&host, "sidebar", json!({"type": "reflect"})).await.result;
        assert_eq!(r["sentence"], MAN, "{r}");
        let bytes = r["view"]["bytes"].as_str().expect("an html view");
        let k = bytes.find("data-agent=\"kernels\"").expect("the kernel list's view");
        let a = bytes.find("data-agent=\"agents\"").expect("the agent list's view");
        assert!(k < a, "the kernel list first");
        assert!(!bytes.contains("{{agent}}"), "each child named its own id");
        let calls = r["view"]["calls"].as_object().expect("calls");
        assert_eq!(calls["kernels"], json!(["reflect", "watch"]));
        assert_eq!(calls["agents"], json!(["reflect", "watch"]));
        assert_eq!(calls["kernel"], json!(["reflect"]), "the agent list's read of the tree");
    }
}
