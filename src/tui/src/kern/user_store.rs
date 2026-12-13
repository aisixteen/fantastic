//! THE USER'S HOME (`home`, the blueprint's record; owner 2026-10-12): the keys,
//! set-ups and stored fantastic locations kept in the user's home
//! (`fantastic_user_home_store::user_store`). Its html view is its `reflect`'s.

use serde_json::{json, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

/// The agent's id.
pub const ID: &str = fantastic_setup::saved::HOME_ID;

/// The canvas this run serves, told to `home` — written into this fantastic's
/// home folder while it is registered, for a manager to open.
pub async fn set_canvas(host: &Host, url: &str, done: Done<Result<(), String>>) {
    host.operator_then(ID, json!({"type": "set_canvas", "url": url}), move |out| async move {
        done(match out.result.get("error").and_then(Value::as_str) {
            Some(e) => Err(format!("`{ID}` set_canvas: {e}")),
            None => Ok(()),
        })
        .await;
    })
    .await;
}
