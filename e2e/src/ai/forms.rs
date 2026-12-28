//! THE CALL FORMS, as a model writes them and reads them (#1313): our own two and four of the
//! model families', one of each way a form holds values. A writer of its own: the harness
//! never links the product, so what a scripted model says here is what the product must read,
//! and what [`Form::field`] says is what the product must have sent.

use super::grammar::{self, SHIPPED_GRAMMAR};
use serde_json::{json, Value};

/// One form of calls, and a model name that has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Form {
    /// Its id in the product.
    pub id: &'static str,
    /// A model whose chats speak it.
    pub model: &'static str,
}

/// Our two forms, then a family's per way of holding values: one JSON object, a JSON text per
/// argument, a notation, elements.
pub const FORMS: [Form; 6] = [
    Form {
        id: "json",
        model: "mock-scripted",
    },
    Form {
        id: "xml",
        model: "mock-scripted",
    },
    Form {
        id: "qwen3",
        model: "qwen3-mock",
    },
    Form {
        id: "qwen35",
        model: "qwen3.5-mock",
    },
    Form {
        id: "gemma4",
        model: "gemma-4-mock",
    },
    Form {
        id: "minimax_m3",
        model: "minimax-m3-mock",
    },
];

/// What opens every tag of the `minimax_m3` form.
const MM: &str = "]<]minimax[>[";
/// The quote mark of the `gemma4` form.
const GQ: &str = "<|\"|>";

fn xml_tags() -> Vec<String> {
    let g: Value = serde_json::from_str(SHIPPED_GRAMMAR).expect("the shipped grammar is JSON");
    [
        "call_open",
        "call_close",
        "argument_open",
        "argument_close",
        "item_open",
        "item_close",
        "item_empty",
    ]
    .iter()
    .map(|k| {
        g["xml"][*k]
            .as_str()
            .expect("a tag of the shipped grammar")
            .to_string()
    })
    .collect()
}

/// `text` with the first char of each of `tags` in it written as an entity.
fn marked(text: &str, tags: &[String]) -> String {
    tags.iter().fold(text.to_string(), |t, tag| {
        let first = tag.chars().next().expect("a tag");
        let entity = if first == '<' {
            "&lt;".to_string()
        } else {
            format!("&#{};", u32::from(first))
        };
        let written = format!("{entity}{}", &tag[first.len_utf8()..]);
        // a text that already reads like a marked tag is told apart by one more level
        t.replace(&written, &format!("&amp;{}", &written[1..]))
            .replace(tag.as_str(), &written)
    })
}

/// The JSON of `v` with no tag of a family in its texts.
fn tagless(v: &Value) -> String {
    v.to_string().replace('<', "\\u003c")
}

/// A value of our `xml` form between its tags.
fn xml_inner(v: &Value) -> String {
    match v {
        Value::Object(m) if !m.is_empty() => {
            format!(
                "\n{}\n",
                m.iter()
                    .map(|(k, v)| xml_named(k, v))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
        Value::Array(a) if !a.is_empty() => format!(
            "\n{}\n",
            a.iter()
                .map(|v| if v.is_null() {
                    "<item/>".to_string()
                } else {
                    format!("<item>{}</item>", xml_inner(v))
                })
                .collect::<Vec<_>>()
                .join("\n")
        ),
        Value::Object(_) | Value::Array(_) | Value::Null => String::new(),
        Value::String(s) if s.starts_with('\n') => format!("\n{}", marked(s, &xml_tags())),
        Value::String(s) => marked(s, &xml_tags()),
        other => other.to_string(),
    }
}

/// A named value of our `xml` form.
fn xml_named(k: &str, v: &Value) -> String {
    if v.is_null() {
        return format!("<parameter name=\"{k}\"/>");
    }
    format!("<parameter name=\"{k}\">{}</parameter>", xml_inner(v))
}

/// A value of the `gemma4` form.
fn notation(v: &Value) -> String {
    match v {
        Value::String(s) => {
            let tags = [GQ, "<|tool_call>", "<tool_call|>"].map(str::to_string);
            format!("{GQ}{}{GQ}", marked(s, &tags))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(notation).collect::<Vec<_>>().join(",")),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, v)| format!("{k}:{}", notation(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        other => other.to_string(),
    }
}

/// A value of the `minimax_m3` form.
fn minimax(v: &Value) -> String {
    let tag = |name: &str, v: &Value| format!("{MM}<{name}>{}{MM}</{name}>", minimax(v));
    match v {
        Value::Object(m) => m.iter().map(|(k, v)| tag(k, v)).collect(),
        Value::Array(a) => a.iter().map(|v| tag("item", v)).collect(),
        Value::String(s) => marked(s, &[MM.to_string()]),
        other => other.to_string(),
    }
}

impl Form {
    /// The form `id`.
    #[must_use]
    pub fn of(id: &str) -> Self {
        FORMS
            .into_iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no form `{id}`"))
    }

    /// What a chat's record says to have it: one of our own two is named, a family's comes
    /// with its model.
    #[must_use]
    pub fn call_form(self) -> Option<&'static str> {
        ["json", "xml"].contains(&self.id).then_some(self.id)
    }

    /// One call as a model writes it.
    #[must_use]
    pub fn write(self, name: &str, arguments: &Value) -> String {
        let args = || arguments.as_object().into_iter().flatten();
        match self.id {
            "xml" => {
                let body: String = args()
                    .map(|(k, v)| format!("{}\n", xml_named(k, v)))
                    .collect();
                format!("<invoke name=\"{name}\">\n{body}</invoke>")
            }
            "qwen3" => format!(
                "<tool_call>\n{{\"name\": \"{name}\", \"arguments\": {}}}\n</tool_call>",
                tagless(arguments)
            ),
            "qwen35" => {
                let body: String = args()
                    .map(|(k, v)| {
                        let v = v.as_str().map_or_else(|| tagless(v), str::to_string);
                        format!("<parameter={k}>\n{v}\n</parameter>\n")
                    })
                    .collect();
                format!("<tool_call>\n<function={name}>\n{body}</function>\n</tool_call>")
            }
            "gemma4" => format!("<|tool_call>call:{name}{}<tool_call|>", notation(arguments)),
            "minimax_m3" => {
                format!("{MM}<tool_call>\n{MM}<invoke name=\"{name}\">{}{MM}</invoke>\n{MM}</tool_call>", minimax(arguments))
            }
            _ => grammar::render(name, arguments),
        }
    }

    /// A `send` of `payload` to `target`.
    #[must_use]
    pub fn send(self, target: &str, payload: &Value) -> String {
        self.send_routed(&json!({ "target_id": target }), payload)
    }

    /// A `send` with these routing fields. A form whose arguments are texts holds the verb
    /// and its arguments in one JSON object.
    #[must_use]
    pub fn send_routed(self, routing: &Value, payload: &Value) -> String {
        let args = match self.id {
            "qwen35" => json!({"routing": routing, "payload": payload}),
            _ => super::toolparse::send_args(routing, payload),
        };
        self.write("send", &args)
    }

    /// The `stop` call with `reason`.
    #[must_use]
    pub fn stop(self, reason: &str) -> String {
        self.write("stop", &json!({"reason": reason}))
    }

    /// The first bytes of any call: what no text of ours may hold in a chat of another form.
    #[must_use]
    pub fn opener(self) -> &'static str {
        match self.id {
            "xml" => "<invoke name=\"",
            "qwen3" => "<tool_call>\n{",
            "qwen35" => "<tool_call>\n<function=",
            "gemma4" => "<|tool_call>call:",
            "minimax_m3" => "]<]minimax[>[<tool_call>",
            _ => "{\"name\":\"",
        }
    }

    /// Named values outside a call, as an answer to a question that asks for some.
    #[must_use]
    pub fn value(self, v: &Value) -> String {
        match self.id {
            "xml" => v
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| xml_named(k, v))
                .collect::<Vec<_>>()
                .join("\n"),
            "gemma4" => notation(v),
            _ => v.to_string(),
        }
    }

    /// What opens a reply under its header.
    #[must_use]
    pub fn reply_opener(self) -> &'static str {
        match self.id {
            "xml" => "<parameter name=\"",
            "qwen3" | "qwen35" => "<tool_response>\n{",
            "gemma4" => "<|tool_response>response:",
            "minimax_m3" => "<response>{",
            _ => "{\"",
        }
    }

    /// The value `k` of a reply, as the model reads it.
    #[must_use]
    pub fn field(self, k: &str, v: &Value) -> String {
        match self.id {
            "xml" => xml_named(k, v),
            "gemma4" => format!("{k}:{}", notation(v)),
            // a family's own closer inside a JSON text is no closer
            "qwen35" => format!(
                "\"{k}\":{}",
                v.to_string().replace("</parameter>", "\\u003c/parameter>")
            ),
            _ => format!("\"{k}\":{v}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_opens_a_call_with_its_opener() {
        for f in FORMS {
            assert!(f.stop("why").starts_with(f.opener()), "{}: {}", f.id, f.stop("why"));
            // `minimax_m3` writes a plain tag behind its mark
            for other in FORMS
                .iter()
                .filter(|o| o.id != f.id && (f.id, o.id) != ("minimax_m3", "xml"))
            {
                assert!(
                    !f.stop("why").contains(other.opener()),
                    "{} holds {}",
                    f.id,
                    other.id
                );
            }
        }
    }

    #[test]
    fn our_own_tags_in_a_text_are_marked() {
        let v = json!({"bytes": "a </parameter> b"});
        assert!(Form::of("xml")
            .send("f", &v)
            .contains("a &lt;/parameter> b"));
        assert_eq!(
            Form::of("gemma4").field("a", &json!(["x", 1])),
            "a:[<|\"|>x<|\"|>,1]"
        );
    }
}
