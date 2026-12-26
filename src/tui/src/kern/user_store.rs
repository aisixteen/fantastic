//! THE USER'S HOME (the `user_store.tools` agent, the blueprint's `home`; owner 2026-10-12): the
//! stored fantastic locations kept in the user's home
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kern::scripted::{host, Scripted};
    use fantastic_host::cps::run;
    use fantastic_host::find::HOME;

    const URL: &str = "http://127.0.0.1:8123/c/";

    #[tokio::test]
    async fn the_home_is_told_the_canvas_and_its_refusal_comes_back() {
        for (tag, reply, want) in [
            ("told", json!({"canvas": URL}), Ok(())),
            (
                "refused",
                json!({"error": "the home cannot be written"}),
                Err("`mine` set_canvas: the home cannot be written".to_string()),
            ),
        ] {
            let (home, mut asked) = Scripted::new(json!({"set_canvas": reply}));
            let agents = [("mine", HOME, json!({}))];
            let (h, dir) = host(
                &format!("home-{tag}"),
                json!({}),
                &agents,
                vec![(HOME, home)],
            );
            assert_eq!(run(|d| set_canvas(&h, URL, d)).await, want);
            assert_eq!(asked.of("set_canvas")["url"], URL);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn a_tree_with_no_home_or_with_two_is_refused() {
        let two = [("a", HOME, json!({})), ("b", HOME, json!({}))];
        for (tag, agents, says) in [("none", &two[..0], "holds no"), ("two", &two[..], "(a, b)")] {
            let (h, dir) = host(&format!("home-{tag}"), json!({}), agents, vec![]);
            let e = run(|d| set_canvas(&h, URL, d)).await.unwrap_err();
            assert!(e.contains(HOME) && e.contains(says), "{e}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
