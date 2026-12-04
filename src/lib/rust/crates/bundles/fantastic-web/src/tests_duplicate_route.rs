//! TWO CHILDREN, ONE LITERAL ROUTE: refused, never silently shadowed. Route
//! resolution is first-match-wins, so the second declaration of the same literal
//! `(kind, method, path)` could never answer. ONE catch-all websocket
//! pattern per host: a second `/{host_id}/ws` leg is refused the same way,
//! naming both legs (#559). The twin of python
//! `web/tests/test_mount.py::test_two_children_declaring_the_same_literal_route_path_are_refused_at_boot`
//! and the four tests beside it.

use super::*;
use crate::routes::{resolve, Resolved};

/// A leg that declares ONE configurable route.
struct DupLeg(Value);

fantastic_kernel::stand_in_verbs!(dup_verbs {
    GetRoutes "get_routes" {}
});

#[async_trait::async_trait]
impl fantastic_kernel::Handler for DupLeg {
    type Call = dup_verbs::Call;
    fn name(&self) -> &str {
        "dup_leg"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        dup_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        dup_verbs::dynamic_verbs(agent)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        if let dup_verbs::Call::GetRoutes(_) = call {
            return Ok(Some(json!({"routes": [self.0.clone()]})));
        }
        Ok(None)
    }
}

fn ws(path: &str) -> Value {
    json!({"kind": "websocket", "path": path})
}

fn http_get(path: &str) -> Value {
    json!({"kind": "http", "method": "GET", "path": path})
}

async fn make(kernel: &Arc<Kernel>, rec: Value) {
    let mut p = json!({"type": "create_agent"});
    for (k, v) in rec.as_object().unwrap() {
        p[k] = v.clone();
    }
    let r = fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(AgentId::from("kernel"), p)])
        .await
        .remove(0)
        .result;
    assert_eq!(r["id"], rec["id"], "{r}");
}

fn leg_rec(web_id: &str, id: &str, module: &str) -> Value {
    json!({"parent_id": web_id, "handler_module": module, "id": id})
}

/// A kernel with a web host `web_id` on a free port, no children yet. `legs`
/// registers each `(module, routes)` bundle.
async fn host(tmp: &TempDir, web_id: &str, legs: Vec<(&str, Value)>) -> Arc<Kernel> {
    host_with(tmp, web_id, legs, true).await
}

/// `port_now: false` creates the host WITHOUT a port (create-time boot refuses,
/// nothing serves); the caller sets it with [`give_port`] once the children exist.
async fn host_with(
    tmp: &TempDir,
    web_id: &str,
    legs: Vec<(&str, Value)>,
    port_now: bool,
) -> Arc<Kernel> {
    let port = free_port();
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, WebBundle);
    for (module, route) in legs {
        kernel.bundles.register(module, DupLeg(route));
    }
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let mut rec = json!({"parent_id": "kernel", "handler_module": HANDLER_MODULE,

               "id": web_id});
    if port_now {
        rec["port"] = json!(port);
    }
    make(&kernel, rec).await;
    kernel
}

/// A port number no parallel test can take: bound (so no other test's server or
/// the OS can hand it out again) but never listening. A bare `free_port()` is
/// released at once and a parallel test can bind it mid-test. The refusal guard
/// is the `running` check on the boot reply, not anything on the port.
fn held_refusing_port() -> (u16, tokio::net::TcpSocket) {
    let sock = tokio::net::TcpSocket::new_v4().expect("socket");
    sock.bind("127.0.0.1:0".parse().unwrap()).expect("bind 0");
    let port = sock.local_addr().expect("local addr").port();
    (port, sock)
}

async fn give_port(kernel: &Arc<Kernel>, web_id: &str, port: u16) {
    let r = fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": web_id, "port": port}),
        )])
        .await
        .remove(0)
        .result;
    assert!(r.get("error").is_none(), "{r}");
}

async fn verb(kernel: &Arc<Kernel>, web_id: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(AgentId::from(web_id), payload)])
        .await
        .remove(0)
        .result
}

fn table_of(web_id: &str) -> Arc<AsyncRwLock<crate::routes::RouteTable>> {
    SERVERS
        .lock()
        .get(&AgentId::from(web_id))
        .map(|h| Arc::clone(&h.table))
        .expect("a running host")
}

/// The refusal ran BEFORE any bind. The held port makes an early `start_serving`
/// fail its bind, which REMOVES the host's `SERVERS` entry and leaves no task, so
/// "no task" alone cannot see it. A refused boot keeps its entry (inserted by the
/// boot, untouched by the refusal) with no task: an entry gone means
/// `start_serving` ran, a task present means it bound.
fn assert_never_served(web_id: &str) {
    let (present, has_task) = {
        let servers = SERVERS.lock();
        let handle = servers.get(&AgentId::from(web_id));
        (handle.is_some(), handle.is_some_and(|h| h.task.is_some()))
    };
    assert!(
        present,
        "start_serving ran before the refusal (its failed bind removed the entry)"
    );
    assert!(!has_task, "no serving task may start");
}

#[tokio::test]
async fn two_children_declaring_the_same_literal_route_path_are_refused_at_boot() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_dup_boot";
    let kernel = host_with(
        &tmp,
        web_id,
        vec![
            ("dup_a.tools", ws("/shared/ws")),
            ("dup_b.tools", ws("/shared/ws")),
        ],
        false,
    )
    .await;
    make(&kernel, leg_rec(web_id, "a_dup", "dup_a.tools")).await;
    make(&kernel, leg_rec(web_id, "b_dup", "dup_b.tools")).await;
    let (port, _held) = held_refusing_port();
    give_port(&kernel, web_id, port).await;
    let r = verb(&kernel, web_id, json!({"type": "boot"})).await;
    let text = r.to_string();
    assert!(r.get("running").is_none(), "boot must refuse: {r}");
    for needle in ["RuntimeError", "/shared/ws", "a_dup", "b_dup"] {
        assert!(text.contains(needle), "{needle} missing: {r}");
    }
    assert_never_served(web_id);
    stop(&kernel, web_id).await;
}

#[tokio::test]
async fn a_duplicate_literal_route_is_refused_on_mount_too() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_dup_mount";
    let kernel = host(
        &tmp,
        web_id,
        vec![
            ("dup_a.tools", ws("/shared/ws")),
            ("dup_b.tools", ws("/shared/ws")),
        ],
    )
    .await;
    make(&kernel, leg_rec(web_id, "a_dup", "dup_a.tools")).await;
    let r = verb(&kernel, web_id, json!({"type": "boot"})).await;
    assert_eq!(r["running"], true, "boot: {r}");
    make(&kernel, leg_rec(web_id, "b_dup", "dup_b.tools")).await;
    let r = verb(
        &kernel,
        web_id,
        json!({"type": "mount", "child_id": "b_dup"}),
    )
    .await;
    let err = r["error"]
        .as_str()
        .unwrap_or_else(|| panic!("no error: {r}"));
    for needle in ["/shared/ws", "a_dup", "b_dup"] {
        assert!(err.contains(needle), "{needle} missing: {r}");
    }
    let table = table_of(web_id);
    let t = table.read().await;
    assert!(t.paths_for(&AgentId::from("b_dup")).is_empty());
    match resolve(&t, "/shared/ws", &axum::http::Method::GET, true) {
        Resolved::Full(route, _) => {
            assert!(matches!(route.handler, crate::routes::Handler::Ws(ref l) if l.0 == "a_dup"))
        }
        _ => panic!("the first leg must still answer"),
    }
    drop(t);
    stop(&kernel, web_id).await;
}

#[tokio::test]
async fn a_second_catch_all_ws_leg_is_refused_at_boot_naming_both() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_dup_pattern";
    let kernel = host_with(
        &tmp,
        web_id,
        vec![
            ("dup_a.tools", ws("/{host_id}/ws")),
            ("dup_b.tools", ws("/{host_id}/ws")),
        ],
        false,
    )
    .await;
    make(&kernel, leg_rec(web_id, "a_dup", "dup_a.tools")).await;
    make(&kernel, leg_rec(web_id, "b_dup", "dup_b.tools")).await;
    let (port, _held) = held_refusing_port();
    give_port(&kernel, web_id, port).await;
    let r = verb(&kernel, web_id, json!({"type": "boot"})).await;
    let text = r.to_string();
    assert!(r.get("running").is_none(), "boot must refuse: {r}");
    for needle in [
        "RuntimeError",
        "/{host_id}/ws",
        "a_dup",
        "b_dup",
        "catch-all",
    ] {
        assert!(text.contains(needle), "{needle} missing: {r}");
    }
    assert_never_served(web_id);
    stop(&kernel, web_id).await;
}

#[tokio::test]
async fn a_second_catch_all_ws_leg_is_refused_on_mount_too() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_dup_pattern_mount";
    let kernel = host(
        &tmp,
        web_id,
        vec![
            ("dup_a.tools", ws("/{host_id}/ws")),
            ("dup_b.tools", ws("/{host_id}/ws")),
        ],
    )
    .await;
    make(&kernel, leg_rec(web_id, "a_dup", "dup_a.tools")).await;
    let r = verb(&kernel, web_id, json!({"type": "boot"})).await;
    assert_eq!(r["running"], true, "boot: {r}");
    make(&kernel, leg_rec(web_id, "b_dup", "dup_b.tools")).await;
    let r = verb(
        &kernel,
        web_id,
        json!({"type": "mount", "child_id": "b_dup"}),
    )
    .await;
    let err = r["error"]
        .as_str()
        .unwrap_or_else(|| panic!("no error: {r}"));
    for needle in ["/{host_id}/ws", "a_dup", "b_dup"] {
        assert!(err.contains(needle), "{needle} missing: {r}");
    }
    let table = table_of(web_id);
    let t = table.read().await;
    assert!(t.paths_for(&AgentId::from("b_dup")).is_empty());
    match resolve(&t, "/anything/ws", &axum::http::Method::GET, true) {
        Resolved::Full(route, _) => {
            assert!(matches!(route.handler, crate::routes::Handler::Ws(ref l) if l.0 == "a_dup"))
        }
        _ => panic!("the first leg must still answer"),
    }
    drop(t);
    stop(&kernel, web_id).await;
}

#[tokio::test]
async fn the_same_literal_path_with_different_kinds_or_methods_is_allowed() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_dup_kinds";
    let post = json!({"kind": "http", "method": "POST", "path": "/shared/_reflect"});
    let kernel = host(
        &tmp,
        web_id,
        vec![
            ("dup_a.tools", ws("/shared/_reflect")),
            ("dup_b.tools", http_get("/shared/_reflect")),
            ("dup_c.tools", post),
        ],
    )
    .await;
    make(&kernel, leg_rec(web_id, "a_dup", "dup_a.tools")).await;
    make(&kernel, leg_rec(web_id, "b_dup", "dup_b.tools")).await;
    make(&kernel, leg_rec(web_id, "c_dup", "dup_c.tools")).await;
    let r = verb(&kernel, web_id, json!({"type": "boot"})).await;
    assert_eq!(r["running"], true, "boot: {r}");
    let table = table_of(web_id);
    for c in ["a_dup", "b_dup", "c_dup"] {
        assert_eq!(
            table.read().await.paths_for(&AgentId::from(c)),
            vec!["/shared/_reflect"]
        );
    }
    stop(&kernel, web_id).await;
}

#[tokio::test]
async fn a_reboot_of_one_child_does_not_conflict_with_itself() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_dup_self";
    let kernel = host(&tmp, web_id, vec![("dup_a.tools", ws("/shared/ws"))]).await;
    make(&kernel, leg_rec(web_id, "a_dup", "dup_a.tools")).await;
    let r = verb(&kernel, web_id, json!({"type": "boot"})).await;
    assert_eq!(r["running"], true, "boot: {r}");
    let r = verb(
        &kernel,
        web_id,
        json!({"type": "mount", "child_id": "a_dup"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(r["mounted"], json!(["/shared/ws"]));
    stop(&kernel, web_id).await;
}
