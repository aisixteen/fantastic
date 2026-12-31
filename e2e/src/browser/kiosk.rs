//! What the kiosk probe (E91 `system_views`) uses: an `emit` frame on the page's own socket, the
//! page-side answers of an agent the machine has no service for, and the facts read from a
//! system agent's own source (its handler module, its `VERBS`).

use serde_json::{json, Value};
use std::path::Path;

/// The agent's own state event, as the wire's `emit` makes it (what a page's watch sees), sent
/// as the page's leg.
///
/// # Errors
/// The socket refused.
pub async fn emit_state(port: u16, target: &str, state: &Value) -> crate::Result<()> {
    let payload = json!({"type": "state", "state": state});
    let path = format!("/{}/ws", super::canvas::CANVAS);
    super::canvas::emit_on(port, &path, target, &payload).await
}

/// JS for a new document: a call of the page whose `target` and verb `answers` names
/// (`{target: {verb: data}}`) goes to the host as ever, and the page is told that data for its
/// answer. `window.__answers` holds them: a probe changes it while the page runs.
#[must_use]
pub fn answers_js(answers: &Value) -> String {
    const HOOK: &str = r"(() => {
  const asked = new Map();
  const send = WebSocket.prototype.send;
  WebSocket.prototype.send = function (d) {
    if (typeof d === 'string') {
      const m = JSON.parse(d), a = m.type === 'call' ? window.__answers[m.target] : undefined;
      if (a !== undefined && m.payload.type in a) asked.set(m.id, a[m.payload.type]);
    }
    return send.call(this, d);
  };
  const told = (e) => {
    if (typeof e.data !== 'string') return e;
    const m = JSON.parse(e.data), p = m.payload;
    if (m.type !== 'event' || p?.type !== 'settle' || !asked.has(p.re)) return e;
    p.data = asked.get(p.re);
    asked.delete(p.re);
    return { data: JSON.stringify(m) };
  };
  const own = Object.getOwnPropertyDescriptor(WebSocket.prototype, 'onmessage');
  Object.defineProperty(WebSocket.prototype, 'onmessage', { ...own, set(fn) { own.set.call(this, (e) => fn(told(e))); } });
})()";
    format!("window.__answers = {answers};\n{HOOK};")
}

/// `(handler module, VERBS)` from `<agents_src>/<agent>.rs`: what the agent is made of and what
/// its view may call.
///
/// # Errors
/// The source cannot be read or has no such constants.
pub fn rust_facts(agents_src: &Path, agent: &str) -> crate::Result<(String, Vec<String>)> {
    let text = std::fs::read_to_string(agents_src.join(format!("{agent}.rs")))?;
    let module = regex::Regex::new(r#"HANDLER_MODULE: &str = "([^"]+)""#)?
        .captures(&text)
        .ok_or(format!("{agent}: no HANDLER_MODULE"))?[1]
        .to_string();
    let body = regex::Regex::new(r"(?s)VERBS: \[&str; \d+\] = \[(.*?)\];")?
        .captures(&text)
        .ok_or(format!("{agent}: no VERBS"))?[1]
        .to_string();
    let verbs = regex::Regex::new(r#""(\w+)""#)?
        .captures_iter(&body)
        .map(|m| m[1].to_string())
        .collect();
    Ok((module, verbs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facts_are_read_from_the_source() {
        let d = crate::oslayer::mkdtemp("e2e-unit-kiosk-").unwrap();
        std::fs::write(d.join("x.rs"), "pub const HANDLER_MODULE: &str = \"x.tools\";\npub const VERBS: [&str; 2] = [\n \"a\", \"b_c\",\n];\n").unwrap();
        assert_eq!(
            rust_facts(&d, "x").unwrap(),
            (
                "x.tools".to_string(),
                vec!["a".to_string(), "b_c".to_string()]
            )
        );
        assert!(rust_facts(&d, "y").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
