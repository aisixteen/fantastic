//! The verbs `web_ws` declares (issue #642): one struct per verb, then `verbs!`. The
//! four inbound verbs are the ones a wire leg shares, declared in the io library
//! (`fantastic_io_bridge::leg`): how an admitted frame becomes the leg's own call.

pub use fantastic_io_bridge::leg::{InboundCall, InboundEmit, InboundStateSubscribe, InboundWatch, OnwardCall};
pub use fantastic_kernel::inquiry::{AnswerInquiry, Inquiries, Inquiry};
use schemars::JsonSchema;
use serde::Deserialize;

/// Declare this surface's route mounts for the parent `web` agent. Returns {routes:[{kind, path}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetRoutes {}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "get_routes" => GetRoutes,
    "inbound_call" => InboundCall,
    "inbound_emit" => InboundEmit,
    "inbound_watch" => InboundWatch,
    "inbound_state_subscribe" => InboundStateSubscribe,
    "inquiry" => Inquiry,
    "inquiries" => Inquiries,
    "answer_inquiry" => AnswerInquiry,
}
