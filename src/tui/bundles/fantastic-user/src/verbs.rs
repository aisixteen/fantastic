//! The verbs `user` declares (issue #642): one struct per verb, then `verbs!` — the
//! list the agent's own entry checks every call against, and that `reflect` and `docs`
//! render. `reflect` is declared once, in the kernel.

use schemars::JsonSchema;
use fantastic_kernel::inquiry::{AnswerInquiry, Inquiries, Inquiry};
use serde::Deserialize;

/// The kernel starts `user`: the scan of the human's programs begins, off the boot's path. Answers nothing.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

/// The cells of a canvas within `radius` of a point, nearest first: its children, where its state places them. Returns {canvas, members:[{id, display_name, handler_module, place:{x,y,w,h,hidden,min,max,pin}}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Around {
    /// A canvas id; absent, the main canvas (the child of `user` with `main: true`).
    #[schemars(length(min = 1))]
    pub canvas: Option<String>,
    /// The point's x.
    pub x: f64,
    /// The point's y.
    pub y: f64,
    /// How far from the point; more than zero.
    #[schemars(schema_with = "positive_number")]
    pub radius: f64,
}

/// The schema of a number greater than zero.
fn positive_number(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    serde_json::from_value(serde_json::json!({
        "type": "number",
        "exclusiveMinimum": 0.0
    }))
    .expect("a number schema")
}

/// The human's programs: every executable on the PATH directories (this process's, merged with the login shell's), the first on PATH winning; `executables.fantastic` is always the running fantastic's own executable. Scanned when `user` boots and kept. Returns {dirs, executables:{name: full path}, self}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Path {
    /// `true` scans again.
    pub rescan: Option<bool>,
}

fantastic_kernel::verbs! {
    "boot" => Boot,
    "around" => Around,
    "path" => Path,
    "inquiry" => Inquiry,
    "inquiries" => Inquiries,
    "answer_inquiry" => AnswerInquiry,
}
