//! The provider side of a request's image bytes (#622).

use super::*;
use crate::declared::ImageRef;
use fantastic_kernel::outcome::Blob;

fn image(r: &str) -> ImageRef {
    ImageRef {
        image_ref: r.to_string(),
        media_type: "image/png".to_string(),
    }
}

fn msgs(v: Value) -> Vec<serde_json::Map<String, Value>> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_object().unwrap().clone())
        .collect()
}

#[test]
fn a_call_with_no_image_is_not_the_binary_entry_s() {
    let kernel = Kernel::new();
    assert_eq!(
        on_binary(
            &kernel,
            "p",
            "x_backend",
            "c~1",
            None,
            Some(Blob::key("data", vec![1]))
        ),
        None
    );
    assert!(take(&kernel, "p", "c~1").is_empty());
}

#[test]
fn an_image_without_its_bytes_is_refused_naming_data() {
    let kernel = Kernel::new();
    let r = on_binary(&kernel, "p", "x_backend", "c~1", Some(&image("5")), None).unwrap();
    assert_eq!(r["reason"], MISSING_ARG, "{r}");
    assert_eq!(r["arg"], "data", "{r}");
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .starts_with("x_backend: complete image:"),
        "{r}"
    );
    assert!(take(&kernel, "p", "c~1").is_empty());
}

#[test]
fn the_bytes_are_kept_for_their_request_and_taken_once() {
    let kernel = Kernel::new();
    let r = on_binary(
        &kernel,
        "p",
        "x_backend",
        "c~1",
        Some(&image("5")),
        Some(Blob::key("data", vec![1, 2, 3])),
    );
    assert_eq!(r, Some(json!({"rid": "c~1", "image": "5", "bytes": 3})));
    // another provider or another request does not see them
    assert!(take(&kernel, "q", "c~1").is_empty());
    assert!(take(&kernel, "p", "c~2").is_empty());
    let got = take(&kernel, "p", "c~1");
    assert_eq!(
        got.0.get("5"),
        Some(&("image/png".to_string(), Bytes::from(vec![1, 2, 3])))
    );
    assert!(take(&kernel, "p", "c~1").is_empty(), "taken once");
}

#[test]
fn an_entry_whose_complete_never_came_is_dropped_when_it_is_old() {
    let kernel = Kernel::new();
    let then = Instant::now();
    keep_at(
        &kernel,
        "p",
        "c~old",
        &json!(1),
        "image/png",
        vec![1].into(),
        then,
    );
    let later = then + Duration::from_secs_f64(crate::constants::SEND_TIMEOUT_SECS + 1.0);
    keep_at(
        &kernel,
        "p",
        "c~new",
        &json!(2),
        "image/png",
        vec![2].into(),
        later,
    );
    assert!(take(&kernel, "p", "c~old").is_empty());
    assert!(!take(&kernel, "p", "c~new").is_empty());
}

#[test]
fn each_image_part_gets_its_bytes_as_base64_and_a_plain_message_is_untouched() {
    let mut images = RequestImages::default();
    images.insert(&json!(5), "image/jpeg", vec![0xff, 0x00, 0x10].into());
    let before = json!([
        {"role": "system", "content": "s"},
        {"role": "user", "content": "look", "images": [{"type": "image", "ref": 5, "media_type": "image/jpeg", "width": 2}]},
    ]);
    let mut m = msgs(before.clone());
    with_data(&mut m, &images).unwrap();
    assert_eq!(Value::Object(m[0].clone()), before[0]);
    assert_eq!(
        m[1]["images"],
        json!([{"type": "image", "ref": 5, "media_type": "image/jpeg", "width": 2, "data": "/wAQ"}])
    );
    assert_eq!(
        parts(&Value::Object(m[1].clone())),
        [("image/jpeg", "/wAQ")]
    );
    assert!(parts(&before[0]).is_empty());
    assert_eq!(
        data_url("image/jpeg", "/wAQ"),
        "data:image/jpeg;base64,/wAQ"
    );
}

#[test]
fn a_part_whose_bytes_did_not_arrive_is_named() {
    let mut m = msgs(json!([{"role": "user", "content": "x", "images": [{"ref": "7"}]}]));
    assert_eq!(
        with_data(&mut m, &RequestImages::default()),
        Err("7".to_string())
    );
}

#[test]
fn the_openai_form_puts_each_image_as_a_data_url_before_the_text() {
    let mut m = json!({"role": "user", "content": "look", "images": [
        {"ref": 1, "media_type": "image/png", "data": "AAEC"},
        {"ref": 2, "media_type": "image/jpeg", "data": "/wAQ"},
    ]});
    to_openai_content(&mut m);
    assert_eq!(
        m,
        json!({"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAEC"}},
            {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,/wAQ"}},
            {"type": "text", "text": "look"},
        ]})
    );
    let mut empty = json!({"role": "user", "content": "", "images": [{"ref": 1, "media_type": "image/png", "data": "AAEC"}]});
    to_openai_content(&mut empty);
    assert_eq!(
        empty["content"],
        json!([{"type": "image_url", "image_url": {"url": "data:image/png;base64,AAEC"}}])
    );
    let plain =
        json!({"role": "user", "content": "[image: cat.png · 2×2 · not shown to this model]"});
    let mut same = plain.clone();
    to_openai_content(&mut same);
    assert_eq!(same, plain, "a message with no image keeps its text");
}
