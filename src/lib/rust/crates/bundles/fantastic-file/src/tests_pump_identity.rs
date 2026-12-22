//! The PUMP runs both ends AS THE FILE_BRIDGE itself.
//!
//! Identity comes only from dispatch: `pump` sends its `read_stream` and
//! `write_stream` from inside its own dispatch, so both far ends judge THE BRIDGE
//! — its own lines must reach them. A caller's own lines on the ends play no part:
//! a line `pump` on a bridge lends exactly the reach that bridge has.

use super::*;
use fantastic_kernel::{Agent, Item};
use serde_json::json;

const DATA: &[u8] = b"G-DATA";

async fn op(k: &Arc<Kernel>, target: &str, payload: Value, as_: Option<&str>) -> Value {
    let item = Item::new(AgentId::from(target), payload);
    match as_ {
        None => {
            fantastic_kernel::test_support::send_settled(k, vec![item])
                .await
                .remove(0)
                .result
        }
        Some(who) => {
            fantastic_kernel::test_support::as_agent(
                AgentId::from(who),
                fantastic_kernel::test_support::send_settled(k, vec![item]),
            )
            .await
            .remove(0)
            .result
        }
    }
}

async fn bridge(k: &Arc<Kernel>, tmp: &tempfile::TempDir, id: &str, meta: Value) {
    let dir = tmp.path().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = json!({"type": "create_agent", "parent_id": "kernel",
                       "handler_module": HANDLER_MODULE, "id": id,
                       "root": dir.display().to_string(), "allow": ["."]});
    for (key, v) in meta.as_object().cloned().unwrap() {
        p[key] = v;
    }
    let r = op(k, "kernel_state", p, None).await;
    assert_eq!(r["id"], id, "{r}");
}

/// G holds a file; C may call F's `pump` and `read_stream`; F reaches G only when
/// `f_reaches_g` — both halves of the F→G edge.
async fn wire(tmp: &tempfile::TempDir, f_reaches_g: bool) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel
        .bundles
        .register(HANDLER_MODULE, FileBundle::default());
    let k = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    let f_can = if f_reaches_g {
        json!({"g": {"call": ["read_stream", "write_stream"]}})
    } else {
        json!({})
    };
    bridge(&k, tmp, "g", json!({})).await;
    bridge(&k, tmp, "f", json!({"can": f_can})).await;
    fantastic_kernel::test_support::register(
        &k,
        Agent::new(
            AgentId::from("c"),
            None,
            Some(AgentId::from("kernel_state")),
            json!({"can": {"f": {"call": ["*"]}}})
                .as_object()
                .cloned()
                .unwrap(),
            PathBuf::new(),
            false,
        ),
    );
    let w = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("g"),
            json!({"type": "write_stream", "path": "data.txt", "bytes": null, "truncate": true}),
        )
        .with_binary_key("bytes", DATA.to_vec())],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(w["written"], DATA.len(), "{w}");
    k
}

async fn pump(k: &Arc<Kernel>, as_: &str, args: Value) -> Value {
    let mut p = json!({"type": "pump"});
    for (key, v) in args.as_object().cloned().unwrap() {
        p[key] = v;
    }
    op(k, "f", p, Some(as_)).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pump_reads_and_writes_as_the_bridge() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = wire(&tmp, true).await;
    // C reaches G not at all — the pump's ends are F's sends, not C's
    let direct = op(
        &k,
        "g",
        json!({"type": "read_stream", "path": "data.txt"}),
        Some("c"),
    )
    .await;
    // a denial is the unknown answer
    assert_eq!(direct["reason"], "unknown_agent", "{direct}");
    let out = pump(
        &k,
        "c",
        json!({"source": "g", "source_path": "data.txt", "sink_path": "copy.txt"}),
    )
    .await;
    assert_eq!(out["bytes"], DATA.len(), "{out}");
    assert_eq!(
        std::fs::read(tmp.path().join("f").join("copy.txt")).unwrap(),
        DATA
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pump_cannot_reach_an_end_the_bridge_cannot() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = wire(&tmp, false).await;
    let out = pump(
        &k,
        "c",
        json!({"source": "g", "source_path": "data.txt", "sink_path": "copy.txt"}),
    )
    .await;
    assert_eq!(out["reason"], "transport_error", "{out}");
    let err = out["error"].as_str().unwrap();
    assert!(err.starts_with("pump: read from 'g' failed: {"), "{out}");
    // a denial is the unknown answer
    assert!(err.contains("no agent 'g'"), "{out}");
    assert!(
        !tmp.path().join("f").join("copy.txt").exists(),
        "nothing was copied"
    );
}

/// #1325: one file under two names (a second bridge on the same folder, a link, a hard
/// link) is a pump onto its own source: refused before the first write empties it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pump_onto_the_same_file_under_another_name_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = wire(&tmp, true).await;
    let g = tmp.path().join("g");
    let r = op(
        &k,
        "kernel_state",
        json!({"type": "update_agent", "id": "f", "root": g.display().to_string()}),
        None,
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(g.join("big.bin"), &data).unwrap();
    fantastic_kernel::test_support::symlink("big.bin", g.join("link.bin")).unwrap();
    std::fs::hard_link(g.join("big.bin"), g.join("hard.bin")).unwrap();
    for args in [
        json!({"source_path": "big.bin", "sink": "g"}),
        json!({"source_path": "big.bin", "sink_path": "link.bin"}),
        json!({"source_path": "big.bin", "sink_path": "hard.bin"}),
    ] {
        let out = pump(&k, "c", args.clone()).await;
        assert_eq!(out["reason"], "bad_arg", "{args}: {out}");
        assert_eq!(out["arg"], "sink_path", "{args}: {out}");
        assert!(std::fs::read(g.join("big.bin")).unwrap() == data, "{args}");
    }
}
