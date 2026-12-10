//! The file bridge's clamp and allow list, end to end through a real kernel: `..` and absolute
//! escapes, symlinks that point out of the root or at an unexposed file, writes that never follow
//! a (swapped) link, atomic writes, `allow` read live by every verb, and the raw-bytes stream round
//! trip. Moved from the e2e probe `file_clamp` (#930): one crate owns the behaviour, so a unit
//! test checks it.

use super::*;
use fantastic_kernel::test_support::symlink;
use fantastic_kernel::{Agent, Item};
use serde_json::json;

const SECRET: &str = "secret-in-root-not-exposed";
const OUTSIDE: &str = "outside-the-root-but-in-the-working-dir";
const FOREIGN: &str = "foreign-file-outside-the-working-dir";
const CHUNK: usize = 65536;

/// A bridge `fb` serving `work/box` and exposing `pub` and `bin`; beside it, a secret in the root
/// (not exposed), a file in the working dir and a foreign file outside it, and three links in `pub`.
struct Rig {
    _tmp: tempfile::TempDir,
    k: Arc<Kernel>,
    work: PathBuf,
    bx: PathBuf,
    foreign: PathBuf,
}

async fn rig() -> Rig {
    let tmp = tempfile::TempDir::new().unwrap();
    let work = tmp.path().join("work");
    let bx = work.join("box");
    let foreign = tmp.path().join("foreign").join("foreign.txt");
    for d in [
        bx.join("pub"),
        bx.join("bin"),
        foreign.parent().unwrap().to_path_buf(),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(&foreign, FOREIGN).unwrap();
    std::fs::write(bx.join("pub/a.txt"), "alpha\nbeta\n").unwrap();
    std::fs::write(bx.join("bin/b.txt"), "bee\n").unwrap();
    std::fs::write(bx.join("secret.txt"), SECRET).unwrap();
    std::fs::write(work.join("outside.txt"), OUTSIDE).unwrap();
    symlink(&foreign, bx.join("pub/out_link")).unwrap(); // out of the root and the working dir
    symlink(Path::new("../secret.txt"), bx.join("pub/in_link")).unwrap(); // in the root, unexposed
    symlink(Path::new("a.txt"), bx.join("pub/ok_link")).unwrap(); // stays in the exposed area
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: work.join(".fantastic"),
        work_dir: work.clone(),
    });
    kernel
        .bundles
        .register(HANDLER_MODULE, FileBundle::default());
    let k = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        serde_json::Map::new(),
        work.join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    let made = ask(
        &k,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE, "id": "fb",
               "root": bx.display().to_string(), "allow": ["pub", "bin"]}),
    )
    .await;
    assert_eq!(made["id"], "fb", "{made}");
    Rig {
        _tmp: tmp,
        k,
        work,
        bx,
        foreign,
    }
}

async fn ask(k: &Arc<Kernel>, to: &str, header: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(to), header)])
        .await
        .remove(0)
        .result
}

/// A reply: the handler's JSON, and the binary body that came back beside it (empty if none).
struct Reply {
    data: Value,
    bytes: Vec<u8>,
}

impl std::ops::Index<&str> for Reply {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        &self.data[key]
    }
}

impl std::fmt::Display for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.data)
    }
}

impl Reply {
    fn get(&self, key: &str) -> Option<&Value> {
        self.data.get(key)
    }

    /// The whole reply as text, its binary body too (each byte as one char, latin-1).
    fn whole(&self) -> String {
        let mut txt = self.data.to_string();
        txt.extend(self.bytes.iter().map(|&b| char::from(b)));
        txt
    }
}

fn reply_of(o: fantastic_kernel::Outcome) -> Reply {
    Reply {
        data: o.result,
        bytes: o.body.map(|b| b.bytes.to_vec()).unwrap_or_default(),
    }
}

/// A verb to the bridge over the text channel.
async fn call(k: &Arc<Kernel>, header: Value) -> Reply {
    reply_of(
        fantastic_kernel::test_support::send_settled(
            k,
            vec![Item::new(AgentId::from("fb"), header)],
        )
        .await
        .remove(0),
    )
}

/// A verb to the bridge over the binary channel: the header plus the body at `bytes`.
async fn call_bin(k: &Arc<Kernel>, header: Value, blob: &[u8]) -> Reply {
    reply_of(
        fantastic_kernel::test_support::send_settled(
            k,
            vec![Item::new(AgentId::from("fb"), header).with_binary_key("bytes", blob.to_vec())],
        )
        .await
        .remove(0),
    )
}

async fn set_allow(k: &Arc<Kernel>, allow: Value) -> Value {
    ask(
        k,
        "kernel_state",
        json!({"type": "update_agent", "id": "fb", "allow": allow}),
    )
    .await
}

/// A refusal (a `reason`), and none of `leaks` anywhere in the reply: its binary body too.
fn refused(r: &Reply, leaks: &[&str]) -> bool {
    let txt = r.whole();
    r["reason"].as_str().is_some_and(|s| !s.is_empty()) && !leaks.iter().any(|s| txt.contains(s))
}

fn texts(r: &Reply) -> Vec<String> {
    r["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| x["text"].as_str().unwrap_or("").to_string())
        .collect()
}

fn read_file(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() && !p.is_symlink() {
            walk(&p, out);
        }
        out.push(p);
    }
}

#[tokio::test]
async fn escapes_are_refused_and_leak_nothing() {
    let r = rig().await;
    let ok = call(&r.k, json!({"type": "read", "path": "pub/a.txt"})).await;
    assert_eq!(texts(&ok), ["alpha", "beta"], "an exposed file reads: {ok}");
    for p in [
        "../outside.txt",
        "pub/../../outside.txt",
        "pub/../../../../etc/hosts",
    ] {
        let x = call(&r.k, json!({"type": "read", "path": p})).await;
        assert!(
            refused(&x, &[OUTSIDE, "localhost"]),
            "`..` out of the root refused: {p} -> {x}"
        );
    }
    let x = call(&r.k, json!({"type": "read", "path": "pub/../secret.txt"})).await;
    assert!(
        refused(&x, &[SECRET]) && x["reason"] == "not_found",
        "`..` to an unexposed sibling is not_found: {x}"
    );
    for p in [
        PathBuf::from("/etc/hosts"),
        r.work.join("outside.txt"),
        r.bx.join("pub/a.txt"),
    ] {
        let x = call(&r.k, json!({"type": "read", "path": p.to_string_lossy()})).await;
        assert!(
            refused(&x, &[OUTSIDE, "localhost", "alpha"]),
            "an absolute path is refused: {} -> {x}",
            p.display()
        );
    }
    let x = call(
        &r.k,
        json!({"type": "read_stream", "path": "../outside.txt"}),
    )
    .await;
    assert!(refused(&x, &[OUTSIDE]), "read_stream `..` refused: {x}");
    let x = call(
        &r.k,
        json!({"type": "write", "path": "../escaped.txt", "bytes": "x"}),
    )
    .await;
    assert!(
        refused(&x, &[]) && !r.work.join("escaped.txt").exists(),
        "write `..` refused, nothing written: {x}"
    );
    let abs = r.work.join("abs.txt");
    let x = call(
        &r.k,
        json!({"type": "write", "path": abs.to_string_lossy(), "bytes": "x"}),
    )
    .await;
    assert!(
        refused(&x, &[]) && !abs.exists(),
        "write to an absolute path refused, nothing written: {x}"
    );
}

#[tokio::test]
async fn a_link_out_of_the_root_or_to_an_unexposed_file_serves_nothing() {
    let r = rig().await;
    for (p, leak) in [("pub/out_link", FOREIGN), ("pub/in_link", SECRET)] {
        let x = call(&r.k, json!({"type": "read", "path": p})).await;
        assert!(refused(&x, &[leak]), "read through {p} serves nothing: {x}");
        let x = call(&r.k, json!({"type": "read_stream", "path": p})).await;
        assert!(
            refused(&x, &[leak]),
            "read_stream through {p} serves nothing: {x}"
        );
    }
    let x = call(&r.k, json!({"type": "read", "path": "pub/ok_link"})).await;
    assert_eq!(
        texts(&x),
        ["alpha", "beta"],
        "a link inside the exposed area serves: {x}"
    );
    let x = call(&r.k, json!({"type": "list", "path": "pub"})).await;
    let names: Vec<String> = x["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| e["name"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(
        names.iter().any(|n| n.contains("ok_link"))
            && !names
                .iter()
                .any(|n| n.contains("out_link") || n.contains("in_link")),
        "list hides links that land outside the list: {names:?}"
    );
}

#[tokio::test]
async fn writes_never_follow_a_link_out_even_a_swapped_one() {
    let r = rig().await;
    let secret = r.bx.join("secret.txt");
    for (p, target, before) in [
        ("pub/out_link", r.foreign.clone(), FOREIGN),
        ("pub/in_link", secret.clone(), SECRET),
    ] {
        let x = call(&r.k, json!({"type": "write", "path": p, "bytes": "PWNED"})).await;
        assert!(
            refused(&x, &[]) && read_file(&target) == before,
            "write through {p} refused, target untouched: {x}"
        );
        let x = call(&r.k, json!({"type": "append", "path": p, "bytes": "PWNED"})).await;
        assert!(
            refused(&x, &[]) && read_file(&target) == before,
            "append through {p} refused, target untouched: {x}"
        );
        let x = call_bin(
            &r.k,
            json!({"type": "write_stream", "path": p, "truncate": true}),
            b"PWNED",
        )
        .await;
        assert!(
            refused(&x, &[]) && read_file(&target) == before,
            "write_stream through {p} refused, target untouched: {x}"
        );
    }
    let swap = r.bx.join("pub/swap.txt");
    let x = call(
        &r.k,
        json!({"type": "write", "path": "pub/swap.txt", "bytes": "v1"}),
    )
    .await;
    assert_eq!(x["size"], 2, "a regular write: {x}");
    std::fs::remove_file(&swap).unwrap();
    symlink(&r.foreign, &swap).unwrap();
    let x = call(
        &r.k,
        json!({"type": "write", "path": "pub/swap.txt", "bytes": "v2"}),
    )
    .await;
    assert!(
        refused(&x, &[]) && read_file(&r.foreign) == FOREIGN && swap.is_symlink(),
        "a write after the file was swapped for an outward link is refused: {x}"
    );
    std::fs::remove_file(&swap).unwrap();
    symlink(Path::new("../secret.txt"), &swap).unwrap();
    let x = call(
        &r.k,
        json!({"type": "write", "path": "pub/swap.txt", "bytes": "v3"}),
    )
    .await;
    assert!(
        refused(&x, &[]) && read_file(&secret) == SECRET,
        "...and for a link to an unexposed file: {x}"
    );
}

#[tokio::test]
async fn an_atomic_write_leaves_no_temp_file_and_creates_its_parent_dirs() {
    let r = rig().await;
    for i in 0..5 {
        let body = format!("version {i}\n").repeat(2000);
        let x = call(
            &r.k,
            json!({"type": "write", "path": "pub/doc.txt", "bytes": body}),
        )
        .await;
        assert!(x.get("error").is_none(), "{x}");
    }
    let x = call(
        &r.k,
        json!({"type": "write", "path": "pub/deep/new/doc.txt", "bytes": "nested\n"}),
    )
    .await;
    assert_eq!(x["size"], 7, "a write creates its parent dirs: {x}");
    let mut all = Vec::new();
    walk(&r.bx, &mut all);
    let leftovers: Vec<String> = all
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .filter(|n| n.contains(".tmp") || n.starts_with('.'))
        .collect();
    assert!(
        leftovers.is_empty(),
        "atomic writes leave no temp file: {leftovers:?}"
    );
    assert_eq!(
        read_file(&r.bx.join("pub/doc.txt")),
        "version 4\n".repeat(2000)
    );
}

#[tokio::test]
async fn allow_is_read_live_by_the_next_call() {
    let r = rig().await;
    let x = set_allow(&r.k, json!(["pub"])).await;
    assert_eq!(x["updated"], true, "update_agent allow=[pub]: {x}");
    let x = call(&r.k, json!({"type": "read", "path": "bin/b.txt"})).await;
    assert!(
        x["reason"] == "not_found" && !x.whole().contains("bee"),
        "the next call obeys the narrowed list: {x}"
    );
    let x = call(
        &r.k,
        json!({"type": "write", "path": "bin/new.txt", "bytes": "x"}),
    )
    .await;
    assert!(
        refused(&x, &[]) && !r.bx.join("bin/new.txt").exists(),
        "...writes too: {x}"
    );
    set_allow(&r.k, json!(["pub", "bin"])).await;
    let x = call(&r.k, json!({"type": "read", "path": "bin/b.txt"})).await;
    assert_eq!(
        texts(&x),
        ["bee"],
        "widened again, the next call serves: {x}"
    );
    let x = set_allow(&r.k, json!(["../x"])).await;
    assert!(
        x["error"].as_str().is_some_and(|e| !e.is_empty()) && x["updated"] != true,
        "update_agent refuses an allow entry that climbs out: {x}"
    );
}

#[tokio::test]
async fn streams_carry_raw_bytes_over_several_chunks_and_read_refuses_binary() {
    let r = rig().await;
    let data: Vec<u8> = (0..600).flat_map(|_| 0u8..=255).collect(); // 153600 bytes, every value
    for (i, chunk) in data.chunks(CHUNK).enumerate() {
        let off = i * CHUNK;
        let x = call_bin(
            &r.k,
            json!({"type": "write_stream", "path": "bin/blob.bin", "truncate": off == 0}),
            chunk,
        )
        .await;
        assert!(
            x["written"].as_u64() == Some(chunk.len() as u64)
                && x["offset"].as_u64() == Some(off as u64),
            "write_stream chunk @{off}: {x}"
        );
    }
    assert!(
        std::fs::read(r.bx.join("bin/blob.bin")).unwrap() == data,
        "the disk holds exactly the bytes sent"
    );
    // read back through the kernel dispatch: the raw bytes ride the reply's binary body
    let (mut got, mut off, mut n) = (Vec::new(), json!(0), 0);
    loop {
        let m = call(
            &r.k,
            json!({"type": "read_stream", "path": "bin/blob.bin", "offset": off}),
        )
        .await;
        assert!(!m.bytes.is_empty(), "read_stream returns raw bytes: {m}");
        got.extend_from_slice(&m.bytes);
        off = m["next_offset"].clone();
        n += 1;
        assert_eq!(m["size"], data.len(), "{m}");
        if m["eof"] == true || n >= 20 {
            break;
        }
    }
    assert!(
        got == data && n == 3,
        "read_stream round trip: {} bytes in {n} chunks",
        got.len()
    );
    let m = call(
        &r.k,
        json!({"type": "read_stream", "path": "bin/blob.bin", "offset": 300, "length": 10}),
    )
    .await;
    assert!(
        m.bytes[..] == data[300..310] && m["next_offset"] == 310 && m["eof"] == false,
        "read_stream at an offset: {m}"
    );
    let x = call(&r.k, json!({"type": "read", "path": "bin/blob.bin"})).await;
    assert_eq!(x["reason"], "bad_arg", "`read` refuses a binary file: {x}");
}
