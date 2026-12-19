//! THE USER'S HOME (the `user_store.tools` agent, the blueprint's `home`; owner 2026-10-12): the keys,
//! saved records and stored fantastic locations kept in the user's home
//! (`fantastic_user_home_store::user_store`). Its html view is its `reflect`'s.

use serde_json::{json, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

/// The canvas this run serves, told to the home store (found by its bundle, #920) —
/// written into this fantastic's home folder while it is registered, for a manager to open.
pub async fn set_canvas(host: &Host, url: &str, done: Done<Result<(), String>>) {
    let id = match fantastic_host::find::one(&host.kernel, fantastic_host::find::HOME) {
        Ok(id) => id,
        Err(e) => return done(Err(e)).await,
    };
    host.operator_then(
        &id.clone(),
        json!({"type": "set_canvas", "url": url}),
        move |out| async move {
            done(match out.result.get("error").and_then(Value::as_str) {
                Some(e) => Err(format!("`{id}` set_canvas: {e}")),
                None => Ok(()),
            })
            .await;
        },
    )
    .await;
}
