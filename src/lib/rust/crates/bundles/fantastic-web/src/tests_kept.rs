//! A file the browser keeps (#1514): the tag, the `304`, and a changed file sent at once.

use tempfile::TempDir;

use super::tests::{stage_host, stop};

async fn get(url: &str, tag: Option<&str>) -> reqwest::Response {
    let mut r = reqwest::Client::new().get(url);
    if let Some(t) = tag {
        r = r.header("if-none-match", t);
    }
    r.send().await.expect("get")
}

fn tag(r: &reqwest::Response) -> String {
    assert_eq!(r.headers()["cache-control"], "private, no-cache");
    r.headers()["etag"].to_str().unwrap().to_string()
}

#[tokio::test]
async fn a_file_the_browser_holds_is_not_sent_again_until_it_changes() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_kept", "rest", "fb_kept").await;
    let url = format!("http://127.0.0.1:{port}/fb_kept/file/hello.txt");
    let file = tmp.path().join("served/hello.txt");

    let first = get(&url, None).await;
    let held = tag(&first);
    assert_eq!(first.bytes().await.unwrap().as_ref(), b"hello world\n");

    for asked in [
        held.clone(),
        format!("W/{held}"),
        format!("\"other\", {held}"),
    ] {
        let same = get(&url, Some(&asked)).await;
        assert_eq!(same.status().as_u16(), 304, "{asked}");
        assert_eq!(tag(&same), held);
        assert!(same.bytes().await.unwrap().is_empty());
    }

    // THE SAME LENGTH, other bytes: only the content tells them apart
    std::fs::write(&file, b"HELLO WORLD\n").unwrap();
    let changed = get(&url, Some(&held)).await;
    assert_eq!(changed.status().as_u16(), 200);
    assert_ne!(tag(&changed), held);
    assert_eq!(changed.bytes().await.unwrap().as_ref(), b"HELLO WORLD\n");

    // gone: what the browser holds is not confirmed
    std::fs::remove_file(&file).unwrap();
    assert_eq!(get(&url, Some(&held)).await.status().as_u16(), 404);
    stop(&kernel, "web_kept").await;
}

#[tokio::test]
async fn a_file_of_several_chunks_has_one_tag_and_a_file_over_the_bound_has_none() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_kept2", "rest", "fb_kept2").await;
    let served = tmp.path().join("served");
    let several: Vec<u8> = (0..700_000u32).map(|n| (n % 251) as u8).collect();
    std::fs::write(served.join("several.bin"), &several).unwrap();
    let big = vec![7u8; crate::kept::MAX as usize + 1];
    std::fs::write(served.join("big.bin"), &big).unwrap();

    let url = format!("http://127.0.0.1:{port}/fb_kept2/file/several.bin");
    let first = get(&url, None).await;
    let held = tag(&first);
    assert_eq!(first.headers()["content-length"], "700000");
    assert_eq!(first.bytes().await.unwrap().as_ref(), several.as_slice());
    assert_eq!(get(&url, Some(&held)).await.status().as_u16(), 304);

    let r = get(
        &format!("http://127.0.0.1:{port}/fb_kept2/file/big.bin"),
        Some("*"),
    )
    .await;
    assert_eq!(r.status().as_u16(), 200);
    assert!(r.headers().get("etag").is_none());
    assert!(r.bytes().await.unwrap().as_ref() == big.as_slice());
    stop(&kernel, "web_kept2").await;
}

/// A browser that holds a file asks for it again after the host lost the right to read it.
#[tokio::test]
async fn a_file_the_host_may_not_read_is_not_confirmed() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_kept3", "rest", "fb_kept3").await;
    let url = format!("http://127.0.0.1:{port}/fb_kept3/file/hello.txt");
    let held = tag(&get(&url, None).await);
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![fantastic_kernel::Item::new(
            fantastic_kernel::AgentId::from("kernel"),
            serde_json::json!({"type": "update_agent", "id": "web_kept3", "can": {}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(get(&url, Some(&held)).await.status().as_u16(), 404);
    stop(&kernel, "web_kept3").await;
}

#[tokio::test]
async fn the_page_icon_is_kept_too() {
    let tmp = TempDir::new().unwrap();
    let (kernel, port) = stage_host(&tmp, "web_kept4", "rest", "fb_kept4").await;
    let url = format!("http://127.0.0.1:{port}/_assets/favicon.png");
    let first = get(&url, None).await;
    let held = tag(&first);
    assert!(!first.bytes().await.unwrap().is_empty());
    assert_eq!(get(&url, Some(&held)).await.status().as_u16(), 304);
    stop(&kernel, "web_kept4").await;
}
