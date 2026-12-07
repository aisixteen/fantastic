//! `_binary_path` is a LIST OF STEPS on the GUEST WIRE — the twins of python
//! `io_bridge/tests/test_binary_path_steps.py` (e).
//!
//! A kind-B frame's header names where its raw body belongs, as a JSON array —
//! never a dotted string, which would send bytes at the LITERAL key `"a.b"` out
//! as `"payload.a.b"` and bring them back as a NESTED `a` → `b` slot. A string
//! step is an object key, taken literally;
//! an integer step is a list index. [`CONNECTOR_SRC`] (python's, byte for byte)
//! writes and reads it; the relay decodes and encodes it with the io_bridge codec.
//!
//! A child of `tests`, so it drives the same helpers.

use super::*;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{Blob, Step};
use std::sync::Mutex;

const RAW: &[u8] = b"\x00raw\xff";

/// What the probe was handed: the header, and the body's steps and bytes.
type Got = Arc<Mutex<Vec<Value>>>;

/// python `_echo`: keeps what arrived and answers with bytes at the LITERAL key
/// `x.y` beside a nested `x` → `y`, so the reply crosses the same way back.
struct BinEcho(Got);

fantastic_kernel::stand_in_verbs!(echo_verbs {
    TakeV "take" {
        a: Option<serde_json::Value>,
        #[serde(rename = "a.b")]
        a_b: Option<serde_json::Value>,
        items: Option<Vec<serde_json::Value>>,
    },
    ChunksV "chunks" { items: Option<Vec<serde_json::Value>> },
});

#[async_trait::async_trait]
impl Handler for BinEcho {
    type Call = echo_verbs::Call;
    fn name(&self) -> &str {
        "binpath_echo.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        echo_verbs::VERBS
    }
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        echo_verbs::dynamic_verbs(agent)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(
            json!({"error": format!("text channel: {}", call.payload()["type"])}),
        ))
    }
    async fn handle_binary(
        &self,
        id: &AgentId,
        call: Self::Call,
        body: Option<Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<Blob>), BundleError> {
        // the call as the guest sent it: the keys it carried, beside the body's own
        let header = call.payload();
        // `reflect` is no take
        if matches!(call, echo_verbs::Call::Reflect(_)) {
            return Ok((self.handle(id, call, kernel).await?, None));
        }
        let mut keys: Vec<String> = header
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        if let Some(Step::Key(k)) = body.as_ref().and_then(|b| b.path.first()) {
            keys.push(k.clone());
        }
        keys.sort();
        self.0.lock().unwrap().push(json!({
            "header": header,
            "path": body.as_ref().map(|b| fantastic_bundle::path::steps_value(&b.path)),
            "bytes": body.as_ref().map(|b| b.bytes.to_vec()),
        }));
        let back = fantastic_kernel::body_at(body.as_ref(), "a.b")
            .unwrap_or_default()
            .to_vec();
        Ok((
            Some(json!({"keys": keys, "x.y": null, "x": {"y": "kept"}})),
            Some(Blob::key("x.y", back)),
        ))
    }
}

/// A binary frame's header AS IT CROSSED — `_binary_path` still in it.
fn head_of(frame: &[u8]) -> Value {
    let h = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    serde_json::from_slice(&frame[4..4 + h]).expect("a JSON header")
}

/// One frame off the parent end: `(kind, rest)`.
async fn read_frame(ctrl: &mut fantastic_exec::sys::CtrlStream) -> (u8, Vec<u8>) {
    use tokio::io::AsyncReadExt;
    let mut head = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(10), ctrl.read_exact(&mut head))
        .await
        .expect("no frame within 10s")
        .expect("head");
    let mut body = vec![0u8; u32::from_be_bytes(head) as usize];
    ctrl.read_exact(&mut body).await.expect("body");
    (body[0], body[1..].to_vec())
}

fn spawn_program(py: &Path, code: &str) -> fantastic_exec::spawn::Spawned {
    let argv = vec![
        py.to_string_lossy().to_string(),
        "-u".to_string(),
        "-c".to_string(),
        format!("{CONNECTOR_SRC}{code}"),
    ];
    fantastic_exec::spawn::spawn_job(&argv, "owner_agent", &super::base_env(), ".").expect("spawn")
}

/// The frame a program writes names the literal key; a kind-B reply placed by
/// the kernel's own codec lands at the literal key in the program.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_guest_wire_carries_a_literal_key_both_ways() {
    use tokio::io::AsyncWriteExt;
    let Some(py) = find_real_python() else {
        eprintln!("skipping: no python3");
        return;
    };
    let mut sp = spawn_program(
        &py,
        "r = kernel.send('echo', {'type': 'take', 'a': {'b': 'kept'}, \
         'a.b': b'\\x00raw\\xff', 'items': [1]})\n\
         print(sorted(r), r['x.y'], r['x'])\n",
    );
    let (kind, frame) = read_frame(&mut sp.ctrl).await;
    assert_eq!(kind, b'B');
    let head = head_of(&frame);
    assert_eq!(head["_binary_path"], json!(["payload", "a.b"]), "{head}");
    assert_eq!(
        head["payload"],
        json!({"type": "take", "a": {"b": "kept"}, "a.b": null, "items": [1]})
    );
    let got = fantastic_io_bridge::codec::decode_binary_frame(&frame).expect("a frame");
    assert_eq!(got.body, RAW);
    assert_eq!(
        got.path,
        Some(vec![Step::from("payload"), Step::from("a.b")])
    );

    let reply = json!({"op": "reply", "rid": head["rid"],
                       "data": {"x.y": null, "x": {"y": "kept"}}});
    let path = [Step::from("data"), Step::from("x.y")];
    let wire = fantastic_io_bridge::codec::encode_binary_frame(&reply, &path, b"back");
    assert_eq!(head_of(&wire)["_binary_path"], json!(["data", "x.y"]));
    let body = [b"B".as_slice(), &wire].concat();
    sp.ctrl
        .write_all(&[&(body.len() as u32).to_be_bytes()[..], &body].concat())
        .await
        .expect("write");
    let (stdout, stderr) =
        tokio::time::timeout(Duration::from_secs(10), super::output_of(&mut sp.child))
            .await
            .expect("the program did not finish");
    assert_eq!(
        String::from_utf8_lossy(&stdout).trim(),
        "['x', 'x.y'] b'back' {'y': 'kept'}",
        "{}",
        String::from_utf8_lossy(&stderr)
    );
}

/// A list index is an INTEGER step on the program's frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_guest_wire_carries_a_list_index_from_the_program() {
    let Some(py) = find_real_python() else {
        eprintln!("skipping: no python3");
        return;
    };
    let mut sp = spawn_program(
        &py,
        // held open after the emit: a Windows process that exits with its socket
        // open may close it with a RESET, and the frame races it
        "kernel.emit({'type': 'chunks', 'items': [{'n': 0}, {'data': b'hi'}]})\n\
         import time; time.sleep(3)\n",
    );
    let (kind, frame) = read_frame(&mut sp.ctrl).await;
    assert_eq!(kind, b'B');
    assert_eq!(
        head_of(&frame)["_binary_path"],
        json!(["payload", "items", 1, "data"])
    );
    let got = fantastic_io_bridge::codec::decode_binary_frame(&frame).expect("a frame");
    assert_eq!(
        got.head,
        json!({"op": "emit", "payload": {"type": "chunks", "items": [{"n": 0}, {"data": null}]}})
    );
    assert_eq!(
        got.path,
        Some(vec![
            Step::from("payload"),
            Step::from("items"),
            Step::Index(1),
            Step::from("data")
        ])
    );
    assert_eq!(got.body, b"hi");
    let _ = tokio::time::timeout(Duration::from_secs(10), sp.child.wait()).await;
}

/// The whole guest path: program → relay (decode) → echo → relay (encode) →
/// program. The literal key arrives as ONE key, the reply's literal key comes
/// back as one key, and the kernel's mirror of the call names it too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_round_trips_a_literal_key_through_the_kernel() {
    let Some(py) = find_real_python() else {
        eprintln!("skipping: no python3");
        return;
    };
    let tmp = TempDir::new().unwrap();
    let got: Got = Arc::default();
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, ExecBridgeBundle);
    kernel
        .bundles
        .register("binpath_echo.tools", BinEcho(Arc::clone(&got)));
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
    let a = AgentId::from(agent_id_for(&tmp).as_str());
    for rec in [
        json!({"type": "create_agent", "parent_id": "kernel", "id": a.as_str(),
               "handler_module": HANDLER_MODULE, "allowed": [".*"],
               "cwd": tmp.path().to_string_lossy(),
               "can": {"echo": {"call": ["*"]}}}),
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": "echo",
               "handler_module": "binpath_echo.tools"}),
    ] {
        let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(AgentId::from("kernel_state"), rec)])
            .await
            .remove(0)
            .result;
        assert!(r.get("error").is_none(), "{r}");
    }
    let tap = AgentId::from("tap_binpath");
    let mut tap_rx = kernel.ensure_inbox(&tap);
    assert!(fantastic_kernel::send::as_operator(kernel
        .watch(&AgentId::from("echo"), tap.clone()))
        .await
        .is_none());
    let mut rx = inbox(&kernel, &a);
    let started = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            a.clone(),
            py_start(
                &py,
                "r = kernel.send('echo', {'type': 'take', 'a': {'b': 'kept'}, \
                 'a.b': b'\\x00raw\\xff'})\n\
                 print('GOT', r['keys'], r['x.y'] == b'\\x00raw\\xff', r['x'])\n",
                true,
            ),
        )])
        .await
        .remove(0)
        .result;
    assert!(started.get("error").is_none(), "{started}");
    let done = until(&mut rx, |v| v["type"] == "job_done", 25)
        .await
        .expect("no job_done");
    assert_eq!(done["exit_code"], 0, "{done}");
    assert!(
        json!(fantastic_exec::jobs::printed(&kernel, &a, &done, "stdout"))
            .as_str()
            .unwrap_or("")
            .contains("GOT ['a', 'a.b', 'type'] True {'y': 'kept'}"),
        "{done}"
    );
    assert_eq!(
        *got.lock().unwrap(),
        vec![json!({"header": {"type": "take", "a": {"b": "kept"}},
                    "path": ["a.b"], "bytes": RAW})],
        "the body reached the handler at the literal key"
    );
    let mirrored = tap_rx.try_recv().expect("the call was mirrored");
    assert_eq!(
        serde_json::to_string(&mirrored.payload).unwrap(),
        r#"{"type":"take","a":{"b":"kept"},"a.b":null}"#
    );
    assert_eq!(mirrored.body, Some(Blob::key("a.b", RAW.to_vec())));
}
