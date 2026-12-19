//! `user` — THE ONE HUMAN, as an agent (`user.tools`; owner, 2026-10-03/04: one
//! user, the root of everything that is the human's). The shell itself is the
//! operator; `user` is the person's place in the tree, the parent of the user
//! space and the system helpers.
//!
//! Its verbs are declared in [`verbs`] (`reflect` renders them), its record in
//! [`record`]: `around` (the cells of a canvas near a point: its children, placed where
//! the canvas's state says) and the person's inquiries (the kernel's `inquiry` module).

pub mod record;
pub mod verbs;

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Item, Kernel, Status};
use serde_json::{json, Value};

/// The handler.
pub const HANDLER_MODULE: &str = "user.tools";

/// What the bundle is for: its one short man text; how to call it is rendered from its
/// declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

fn refuse(reason: &str, msg: impl Into<String>) -> Value {
    json!({"error": msg.into(), "reason": reason})
}

/// The `user` bundle.
#[derive(Default)]
pub struct UserBundle;

impl UserBundle {
    /// The main canvas: the one the kernel's root names (`canvas_id`, #1125).
    fn main_canvas(kernel: &Kernel) -> Option<String> {
        kernel
            .root()?
            .record()
            .meta
            .get("canvas_id")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_string)
    }

    /// `around {canvas?, x, y, radius}`: the canvas's own `state` (its
    /// children and where each is placed) is a call (#795), so the verb defers and its
    /// settle answers. `user` asks it as itself: every canvas is under it.
    async fn around(a: verbs::Around, kernel: &Arc<Kernel>) -> Value {
        let canvas = match a.canvas.clone() {
            Some(c) => c,
            None => match Self::main_canvas(kernel) {
                Some(c) => c,
                None => {
                    return refuse(
                        "not_found",
                        "user.around: no main canvas (the root names no `canvas_id`)",
                    )
                }
            },
        };
        let d = match kernel.defer() {
            Ok(d) => d,
            Err(refused) => return refused,
        };
        let k = Arc::clone(kernel);
        // one item, sent from inside this handler: its sender is `user`
        let item = Item::new(AgentId::from(canvas.as_str()), json!({"type": "state"}));
        kernel
            .call_then(item, move |o| async move {
                let state = match o.status {
                    Status::TimedOut if o.result.is_null() => refuse("timed_out", "user: timeout"),
                    _ => o.result,
                };
                let reply = if state.get("error").is_some() {
                    state
                } else {
                    Self::members(&canvas, &a, &state)
                };
                k.settle_deferred(
                    d.pid(),
                    fantastic_kernel::Outcome::of_reply(Some(d.pid()), reply),
                );
            })
            .await;
        Value::Null
    }

    /// The cells of `canvas` within `a.radius` of the point, nearest first, from its
    /// `state` reply: `{id, display_name, handler_module, place}`.
    fn members(canvas: &str, a: &verbs::Around, state: &Value) -> Value {
        let (x, y, radius) = (a.x, a.y, a.radius);
        let mut members: Vec<(f64, Value)> = state
            .get("cells")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let place = c.get("place")?;
                let n = |k: &str| place.get(k).and_then(Value::as_f64);
                let (rx, ry, w, h) = (n("x")?, n("y")?, n("w")?, n("h")?);
                // to the rect's nearest edge; 0 inside
                let dx = (rx - x).max(0.0).max(x - (rx + w));
                let dy = (ry - y).max(0.0).max(y - (ry + h));
                let d = (dx * dx + dy * dy).sqrt();
                (d <= radius).then(|| {
                    (
                        d,
                        json!({
                            "id": c.get("id"),
                            "display_name": c.get("display_name"),
                            "handler_module": c.get("handler_module"),
                            "place": place,
                        }),
                    )
                })
            })
            .collect();
        members.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        json!({"canvas": canvas, "members": members.into_iter().map(|(_, m)| m).collect::<Vec<_>>()})
    }

    fn reflect(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
        json!({
            "id": agent_id.as_str(),
            "handler_module": HANDLER_MODULE,
            "inquiries": fantastic_kernel::inquiry::open_count(kernel, agent_id),
        })
    }
}

#[async_trait]
impl Handler for UserBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let reply = match call {
            verbs::Call::Reflect(_) => self.reflect(agent_id, kernel),
            verbs::Call::Around(a) => Self::around(a, kernel).await,
            // THE PERSON'S INQUIRIES: held, listed, answered (the kernel's `inquiry` module)
            verbs::Call::Inquiry(a) => fantastic_kernel::inquiry::ask(agent_id, a, kernel).await,
            verbs::Call::Inquiries(a) => fantastic_kernel::inquiry::list(agent_id, &a, kernel),
            verbs::Call::AnswerInquiry(a) => {
                fantastic_kernel::inquiry::answer(agent_id, a, kernel).await
            }
        };
        Ok(Some(reply))
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
