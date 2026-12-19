//! A WHOLE CONVERSATION written with a model's bundled chat template: the prompt text a
//! backend that feeds the model raw tokens sends (`stdio_backend`, #863). Every other
//! backend sends its messages to a server, which applies the model's template itself.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use minijinja::{context, Environment};
use serde_json::Value;

use super::{env_for, mj, Source, DIALECTS};

/// The bundled chat template of the dialect [`super::for_model`] picks for `model`
/// (with `call_form`): `None` when that dialect is one of our own forms, which bundle no
/// template.
#[must_use]
pub fn template_of(model: &str, call_form: Option<&str>) -> Option<&'static str> {
    let id = super::for_model(model, call_form).id;
    DIALECTS
        .iter()
        .find(|(i, _, _)| *i == id)
        .and_then(|(_, _, src)| match src {
            Source::Crate { template, .. } => Some(*template),
            Source::Default | Source::Custom(_) => None,
        })
}

/// `messages` written with `model`'s bundled chat template, ending with the generation
/// prompt: the text the model goes on from. Each message passes its `role` and its
/// `content` as text (a non-string content is its JSON text); no `tools` are given, as no
/// backend sends a tools array (the calls are taught in the system prompt).
///
/// # Errors
/// `model`'s dialect bundles no template (it is one of our own forms), or the template
/// refuses the conversation (its `raise_exception`).
pub fn render(model: &str, call_form: Option<&str>, messages: &[Value]) -> Result<String, String> {
    let template = template_of(model, call_form).ok_or_else(|| {
        format!(
            "no chat template is bundled for model `{model}`: its calls are one of our own forms"
        )
    })?;
    let msgs: Vec<Value> = messages
        .iter()
        .map(|m| {
            let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
            let content = m
                .get("content")
                .map(crate::helpers::shown)
                .unwrap_or_default();
            serde_json::json!({"role": role, "content": content})
        })
        .collect();
    let env = env_of(template);
    let tpl = env.get_template("chat").map_err(|e| e.to_string())?;
    tpl.render(context! { messages => mj(&Value::Array(msgs)), add_generation_prompt => true })
        .map_err(|e| format!("the chat template of `{model}` refuses the conversation: {e}"))
}

/// The template environment of `template`, built once per process.
fn env_of(template: &'static str) -> Arc<Environment<'static>> {
    static ENVS: OnceLock<Mutex<HashMap<usize, Arc<Environment<'static>>>>> = OnceLock::new();
    let mut envs = ENVS
        .get_or_init(Mutex::default)
        .lock()
        .expect("template envs");
    Arc::clone(
        envs.entry(template.as_ptr() as usize)
            .or_insert_with(|| Arc::new(env_for(template))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_declared_model_renders_with_its_template_and_the_generation_prompt() {
        let msgs = [
            json!({"role": "system", "content": "be brief"}),
            json!({"role": "user", "content": "hi"}),
        ];
        let out = render("qwen3-8b", None, &msgs).expect("qwen3 renders");
        assert!(out.contains("be brief") && out.contains("hi"), "{out}");
        assert!(out.ends_with("<|im_start|>assistant\n"), "{out:?}");
    }

    #[test]
    fn a_model_on_our_own_form_has_no_template() {
        assert_eq!(template_of("some-unknown-model", None), None);
        assert_eq!(
            template_of("some-unknown-model", Some(super::super::XML_ID)),
            None
        );
        let err = render(
            "some-unknown-model",
            None,
            &[json!({"role": "user", "content": "hi"})],
        )
        .unwrap_err();
        assert!(err.contains("no chat template"), "{err}");
    }

    #[test]
    fn a_non_string_content_is_its_json_text() {
        let out = render(
            "qwen3-8b",
            None,
            &[json!({"role": "user", "content": {"a": 1}})],
        )
        .expect("renders");
        assert!(out.contains("{\"a\":1}"), "{out}");
    }
}
