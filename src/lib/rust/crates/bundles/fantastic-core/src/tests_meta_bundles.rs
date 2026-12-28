//! META BUNDLES — a `bundles/<name>/bundle.yaml` with a `base` and no program: the
//! yaml over a compiled bundle, in RAM. An instance's `handler_module` is the meta
//! bundle; it runs the base's code with the bundle's `record` under its own fields.
//! The base here is the
//! file bridge: any registered bundle will do.

use super::*;

/// A kernel with the root loader and the file bridge, booted on `tmp`.
async fn kernel_with_bundles(tmp: &TempDir, bundles: &[(&str, &str)]) -> Arc<Kernel> {
    for (name, yaml) in bundles {
        write_bundle(tmp, name, yaml);
    }
    let kernel = with_file(tmp);
    crate::folders::load_bundles(&kernel, &tmp.path().join(".fantastic"));
    kernel
}

fn write_bundle(tmp: &TempDir, name: &str, yaml: &str) {
    let folder = tmp.path().join(".fantastic").join("bundles").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("bundle.yaml"), yaml).unwrap();
}

const NOTES: &str = "base: file_bridge.tools\nsentence: A notes folder.\nrecord:\n  root: notes\n  allow: ['.']\n  readonly: true\n";

async fn create(kernel: &Arc<Kernel>, extra: serde_json::Value) -> serde_json::Value {
    let mut p = json!({"type": "create_agent", "parent_id": "kernel"});
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    root_reflect(kernel, p).await
}

fn meta(kernel: &Arc<Kernel>, id: &str) -> serde_json::Map<String, serde_json::Value> {
    kernel.resolve_target(id).unwrap().record().meta.clone()
}

#[tokio::test]
async fn an_instance_of_a_meta_bundle_inherits_its_fields_and_runs_its_base() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join("notes")).unwrap();
    std::fs::write(tmp.path().join("notes").join("a.md"), "hello\n").unwrap();
    let kernel = kernel_with_bundles(&tmp, &[("notes", NOTES)]).await;
    let r = create(&kernel, json!({"id": "n1", "handler_module": "notes"})).await;
    assert_eq!(r["id"], json!("n1"), "{r}");
    let m = meta(&kernel, "n1");
    assert_eq!(m["root"], json!("notes"));
    assert_eq!(m["allow"], json!(["."]));
    let rec = kernel.resolve_target("n1").unwrap().record();
    assert_eq!(
        rec.handler_module.as_deref(),
        Some("notes"),
        "the kind stays the meta bundle"
    );
    // the base's code answers: the file bridge reads its root
    let read = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("n1"),
            json!({"type": "read", "path": "a.md"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(read["lines"][0]["text"], json!("hello"), "{read}");
    // the catalog lists it with its base, and not its fields
    let rows = kernel.bundles.folder_rows();
    let row = rows.iter().find(|r| r["name"] == json!("notes")).unwrap();
    assert_eq!(row["base"], json!("file_bridge.tools"), "{row}");
    assert!(row.get("record").is_none(), "{row}");
}

#[tokio::test]
async fn a_field_the_create_names_overrides_the_inherited_one() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with_bundles(&tmp, &[("notes", NOTES)]).await;
    create(
        &kernel,
        json!({"id": "n2", "handler_module": "notes", "root": "elsewhere"}),
    )
    .await;
    let m = meta(&kernel, "n2");
    assert_eq!(
        m["root"],
        json!("elsewhere"),
        "the instance's own value wins"
    );
    assert_eq!(m["allow"], json!(["."]), "the rest is inherited");
}

#[tokio::test]
async fn bundle_is_no_field_handler_module_is_the_one_kind() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with_bundles(&tmp, &[("notes", NOTES)]).await;
    let r = create(
        &kernel,
        json!({"id": "n3", "handler_module": "file_bridge.tools", "bundle": "notes"}),
    )
    .await;
    assert!(
        r.get("error").is_some(),
        "a `bundle` field is refused, not honoured: {r}"
    );
    assert!(
        kernel.resolve_target("n3").is_none(),
        "nothing was created: {r}"
    );
}

#[tokio::test]
async fn a_meta_bundle_extends_a_meta_bundle_the_nearest_field_wins() {
    let tmp = TempDir::new().unwrap();
    // `drafts` sorts before `notes`: the boot load takes it on a second pass
    let drafts = "base: notes\nsentence: Drafts.\nrecord:\n  root: drafts\n";
    let kernel = kernel_with_bundles(&tmp, &[("notes", NOTES), ("drafts", drafts)]).await;
    create(&kernel, json!({"id": "d1", "handler_module": "drafts"})).await;
    let m = meta(&kernel, "d1");
    assert_eq!(m["root"], json!("drafts"), "the nearer bundle wins");
    assert_eq!(m["readonly"], json!(true), "the farther one fills the rest");
    assert_eq!(kernel.bundles.meta_chain("drafts"), ["drafts", "notes"]);
}

#[tokio::test]
async fn a_meta_bundle_is_refused_naming_the_field() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with_bundles(
        &tmp,
        &[
            ("nobase", "base: no_such.tools\nsentence: s\n"),
            (
                "badrec",
                "base: file_bridge.tools\nsentence: s\nrecord: [1]\n",
            ),
            ("loop_a", "base: loop_b\nsentence: s\n"),
            ("loop_b", "base: loop_a\nsentence: s\n"),
        ],
    )
    .await;
    let rows = kernel.bundles.folder_rows();
    let err = |n: &str| {
        rows.iter().find(|r| r["name"] == json!(n)).unwrap()["error"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    assert!(
        err("nobase").contains("base: 'no_such.tools' is no bundle"),
        "{}",
        err("nobase")
    );
    assert!(
        err("badrec").contains("record: must be a mapping"),
        "{}",
        err("badrec")
    );
    assert!(
        err("loop_a").contains("base:") && err("loop_b").contains("base:"),
        "{rows:?}"
    );
    let r = create(&kernel, json!({"id": "x", "handler_module": "nobase"})).await;
    assert!(
        kernel.bundles.get("nobase").is_none(),
        "a refused meta bundle resolves to nothing: {r}"
    );
}

/// Boot with a folder `name` holding `manifest` beside a good one: the good one loads, and
/// `name` resolves to nothing, no agent of it is made. → the error its catalog row carries.
async fn refused_beside_a_good_one(name: &str, manifest: &[u8]) -> String {
    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join(".fantastic").join("bundles").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("bundle.yaml"), manifest).unwrap();
    let kernel = kernel_with_bundles(&tmp, &[("notes", NOTES)]).await;
    let good = create(&kernel, json!({"id": "n1", "handler_module": "notes"})).await;
    assert_eq!(good["id"], json!("n1"), "the other folder loads: {good}");
    assert!(kernel.bundles.get(name).is_none(), "{name} is no bundle");
    let r = create(&kernel, json!({"id": "x", "handler_module": name})).await;
    assert!(
        r.get("error").is_some() && kernel.resolve_target("x").is_none(),
        "no agent of a refused bundle: {r}"
    );
    let rows = kernel.bundles.folder_rows();
    let row = rows.iter().find(|r| r["name"] == json!(name)).unwrap();
    row["error"].as_str().expect("its error").to_string()
}

/// A `bundle.yaml` that is there and cannot be read as text: the folder is refused with the
/// read's own error.
#[tokio::test]
async fn a_folder_whose_manifest_cannot_be_read_is_refused_with_the_reads_error() {
    let head = b"base: file_bridge.tools\nsentence: ";
    let manifest = [&head[..], b"\xff\n"].concat();
    assert_eq!(
        refused_beside_a_good_one("unread", &manifest).await,
        format!(
            "bundles/unread: 'utf-8' codec can't decode byte 0xff in position {}: \
             invalid start byte",
            head.len()
        )
    );
}

/// A `bundle.yaml` that is no valid yaml: the folder is refused with the parser's words, the
/// line among them.
#[tokio::test]
async fn a_folder_whose_manifest_is_no_yaml_is_refused_naming_the_line() {
    assert_eq!(
        refused_beside_a_good_one("torn", b"base: [file_bridge.tools\n").await,
        "bundles/torn: bundle.yaml does not parse: \
         did not find expected ',' or ']' at line 2, column 1"
    );
}

#[tokio::test]
async fn a_record_loaded_from_disk_inherits_like_a_create() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with_bundles(&tmp, &[("notes", NOTES)]).await;
    let root = kernel.root().unwrap().record();
    let root_map = match serde_json::to_value(&root).unwrap() {
        serde_json::Value::Object(m) => m,
        _ => unreachable!(),
    };
    let child =
        json!({"id": "n9", "handler_module": "notes", "parent_id": root.id, "root": "mine"});
    kernel
        .load_json(&json!({"agents": [root_map, child]}).to_string())
        .unwrap();
    let m = meta(&kernel, "n9");
    assert_eq!(m["root"], json!("mine"), "the record's own field wins");
    assert_eq!(m["allow"], json!(["."]), "the bundle's fills the rest");
}

// ---- EMBEDDED META BUNDLES: a product's own bundle.yaml texts, in RAM ----------------------

#[tokio::test]
async fn an_embedded_meta_bundle_is_inherited_with_nothing_written_to_a_folder() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with_bundles(&tmp, &[]).await;
    kernel.bundles.register_meta_yaml("notes", NOTES).unwrap();
    let r = create(&kernel, json!({"id": "e1", "handler_module": "notes"})).await;
    assert_eq!(r["id"], json!("e1"), "{r}");
    assert_eq!(meta(&kernel, "e1")["root"], json!("notes"));
    assert!(
        !tmp.path()
            .join(".fantastic")
            .join("bundles")
            .join("notes")
            .exists(),
        "no folder is written"
    );
    let rows = kernel.bundles.folder_rows();
    let row = rows.iter().find(|r| r["name"] == json!("notes")).unwrap();
    assert_eq!(row["source"], json!("embedded"), "{row}");
    assert!(row.get("record").is_none(), "{row}");
}

#[tokio::test]
async fn a_folder_bundle_overrides_an_embedded_one_of_the_same_name() {
    let tmp = TempDir::new().unwrap();
    write_bundle(
        &tmp,
        "notes",
        "base: file_bridge.tools\nsentence: Mine.\nrecord:\n  root: mine\n",
    );
    let kernel = with_file(&tmp);
    kernel.bundles.register_meta_yaml("notes", NOTES).unwrap();
    crate::folders::load_bundles(&kernel, &tmp.path().join(".fantastic"));
    create(&kernel, json!({"id": "e2", "handler_module": "notes"})).await;
    assert_eq!(
        meta(&kernel, "e2")["root"],
        json!("mine"),
        "the folder's wins"
    );
    let rows = kernel.bundles.folder_rows();
    let row = rows.iter().find(|r| r["name"] == json!("notes")).unwrap();
    assert_eq!(row["source"], json!("folder"), "{row}");
}

#[tokio::test]
async fn a_refused_folder_leaves_the_embedded_one_live_and_says_why() {
    let tmp = TempDir::new().unwrap();
    write_bundle(
        &tmp,
        "notes",
        "base: file_bridge.tools\nsentence: Bad.\nrecord: [1]\n",
    );
    let kernel = with_file(&tmp);
    kernel.bundles.register_meta_yaml("notes", NOTES).unwrap();
    crate::folders::load_bundles(&kernel, &tmp.path().join(".fantastic"));
    create(&kernel, json!({"id": "e3", "handler_module": "notes"})).await;
    assert_eq!(
        meta(&kernel, "e3")["root"],
        json!("notes"),
        "the embedded one stands"
    );
    let rows = kernel.bundles.folder_rows();
    let row = rows.iter().find(|r| r["name"] == json!("notes")).unwrap();
    assert_eq!(row["source"], json!("embedded"), "{row}");
    assert!(
        row["folder_error"]
            .as_str()
            .unwrap_or("")
            .contains("record"),
        "{row}"
    );
}

#[tokio::test]
async fn an_embedded_meta_bundle_is_refused_naming_the_field() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with_bundles(&tmp, &[]).await;
    let b = &kernel.bundles;
    assert!(b
        .register_meta_yaml("x", "sentence: s\n")
        .unwrap_err()
        .contains("base: required"));
    assert!(b
        .register_meta_yaml("x", "base: no_such.tools\nsentence: s\n")
        .unwrap_err()
        .contains("is no bundle"));
    assert!(b
        .register_meta_yaml("x", "base: file_bridge.tools\n")
        .unwrap_err()
        .contains("sentence: required"));
    assert!(b
        .register_meta_yaml("x", "base: file_bridge.tools\nsentence: s\nrecord: [1]\n")
        .unwrap_err()
        .contains("record:"));
    b.register_meta_yaml("a", "base: file_bridge.tools\nsentence: s\n")
        .unwrap();
    b.register_meta_yaml("b", "base: a\nsentence: s\n").unwrap();
    assert!(b
        .register_meta_yaml("a", "base: b\nsentence: s\n")
        .unwrap_err()
        .contains("leads back"));
}

#[tokio::test]
async fn an_embedded_meta_bundle_extends_an_embedded_one() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_with_bundles(&tmp, &[]).await;
    kernel.bundles.register_meta_yaml("notes", NOTES).unwrap();
    kernel
        .bundles
        .register_meta_yaml(
            "drafts",
            "base: notes\nsentence: Drafts.\nrecord:\n  root: drafts\n",
        )
        .unwrap();
    create(&kernel, json!({"id": "e4", "handler_module": "drafts"})).await;
    let m = meta(&kernel, "e4");
    assert_eq!(m["root"], json!("drafts"), "the nearer wins");
    assert_eq!(m["readonly"], json!(true), "the farther fills the rest");
}
