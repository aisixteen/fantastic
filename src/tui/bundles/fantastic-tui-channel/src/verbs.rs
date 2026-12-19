//! The verb the TUI channel declares: `inbound_call`, the hand-in the kernel already knows
//! by its shape (`fantastic_kernel::declared::HandIn`). `reflect` is declared once, in the
//! kernel.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

/// One call the channel sends onward.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OnwardCall {
    /// The agent the call goes to.
    #[schemars(length(min = 1))]
    pub target: String,
    /// The call: a verb frame with its own `type`.
    pub payload: Value,
}

/// Send `item` onward AS THIS CHANNEL and settle with the onward call's reply: how the person's act in the TUI becomes the channel's own call, judged by the channel's lines.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InboundCall {
    /// The call to send onward.
    pub item: OnwardCall,
}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "inbound_call" => InboundCall,
}
