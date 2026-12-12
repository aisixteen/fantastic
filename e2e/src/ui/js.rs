//! The page side of the driver: one JS prelude every driver expression runs in, and the
//! builder of those expressions. The prelude's only selectors are the ones [`super::Q`]
//! builds (`[data-agent="…"]`, `[data-part="…"]`, `[data-part^="…"]`); it walks every open
//! shadow root, since a renderer draws in its frame body's shadow root.

use serde_json::Value;

/// The helpers an expression body can call:
/// * `all(path)` — every element the path reaches (`path`: an array of selectors, each searched
///   under the elements the one before it reached, shadow roots included); throws `miss` when a
///   step reaches nothing;
/// * `one(path)` — the first of `all(path)`;
/// * `opt(f)` — `f()`, or `null` when it throws `miss`;
/// * `seen(e)` — `""` when `e` is drawn (a box, visible), else why not;
/// * `hit(e)` — `e`'s centre when a click there lands on `e`, else throws why not;
/// * `txt(e)` — the text `e` shows, its shadow root's included (no style or script);
/// * `box(e)` — `{x, y, w, h}` on the screen;
/// * `focused()` — the focused element, through shadow roots;
/// * `within(a, e)` — `e` is `a` or under it, through shadow roots.
pub const PRELUDE: &str = r#"
class Miss extends Error {}
const miss = (m) => { throw new Miss(m); };
const deep = (root, sel) => {
  const out = [];
  const walk = (r) => {
    for (const e of r.querySelectorAll(sel)) out.push(e);
    for (const e of r.querySelectorAll('*')) if (e.shadowRoot) walk(e.shadowRoot);
  };
  if (root.shadowRoot) walk(root.shadowRoot);
  walk(root);
  return out;
};
const all = (path) => {
  let at = [document];
  const done = [];
  for (const sel of path) {
    const next = [...new Set(at.flatMap((r) => deep(r, sel)))];
    if (next.length === 0) miss(done.length ? `no ${sel} in ${done.join(' ')}` : `no ${sel} on the page`);
    done.push(sel);
    at = next;
  }
  return at;
};
const one = (path) => all(path)[0];
const opt = (f) => { try { return f(); } catch (e) { if (e instanceof Miss) return null; throw e; } };
const box = (e) => { const r = e.getBoundingClientRect(); return {x: r.x, y: r.y, w: r.width, h: r.height}; };
const seen = (e) => {
  const r = e.getBoundingClientRect();
  if (!(r.width > 0 && r.height > 0)) return 'it has no box';
  if (e.checkVisibility && !e.checkVisibility({visibilityProperty: true})) return 'it is not visible';
  return '';
};
const within = (a, e) => { for (let n = e; n; n = n.parentNode || n.host) if (n === a) return true; return false; };
const top = (x, y) => {
  let t = document.elementFromPoint(x, y);
  while (t && t.shadowRoot) { const u = t.shadowRoot.elementFromPoint(x, y); if (!u || u === t) break; t = u; }
  return t;
};
const named = (e) => e ? (e.dataset && e.dataset.part ? `[data-part=${e.dataset.part}]` : e.tagName.toLowerCase()) : 'nothing';
const hit = (e) => {
  const why = seen(e);
  if (why) throw new Error(why);
  const b = box(e);
  const x = b.x + b.w / 2, y = b.y + b.h / 2;
  if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) throw new Error(`its centre (${Math.round(x)}, ${Math.round(y)}) is outside the ${innerWidth}x${innerHeight} viewport`);
  const t = top(x, y);
  if (!within(e, t)) throw new Error(`its centre (${Math.round(x)}, ${Math.round(y)}) is covered by ${named(t)}`);
  return {x, y};
};
const txt = (n) => {
  if (n.nodeType === 3) return n.data;
  if (n.nodeType !== 1 && n.nodeType !== 11) return '';
  if (n.nodeType === 1 && (n.tagName === 'STYLE' || n.tagName === 'SCRIPT')) return '';
  let s = '';
  for (const k of (n.nodeType === 1 && n.shadowRoot ? n.shadowRoot.childNodes : n.childNodes)) s += txt(k);
  return s;
};
const focused = () => { let a = document.activeElement; while (a && a.shadowRoot && a.shadowRoot.activeElement) a = a.shadowRoot.activeElement; return a; };
"#;

/// The expression that runs `body` (a JS expression over the prelude's helpers) and answers
/// `{ok: value}`, or `{err: why}` when it throws.
#[must_use]
pub fn wrap(body: &str) -> String {
    format!("(async () => {{ {PRELUDE}\ntry {{ return {{ok: await ({body})}}; }} catch (e) {{ return {{err: String(e && e.message || e)}}; }} }})()")
}

/// A Rust string as a JS string literal.
#[must_use]
pub fn lit(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

/// A list of selectors as a JS array literal.
#[must_use]
pub fn path(sels: &[String]) -> String {
    serde_json::to_string(sels).expect("strings are JSON")
}

/// `{ok}` → its value, `{err}` → the step's error.
///
/// # Errors
/// The page said `err`, or answered neither.
pub fn answer(step: &str, v: Value) -> crate::Result<Value> {
    if let Some(e) = v.get("err") {
        return Err(format!("ui step `{step}` failed: {}", e.as_str().unwrap_or("?")).into());
    }
    match v.get("ok") {
        Some(ok) => Ok(ok.clone()),
        None => Err(format!("ui step `{step}` failed: the page answered {v}").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_answer_is_its_value_or_the_named_step() {
        assert_eq!(answer("x", json!({"ok": 3})).unwrap(), json!(3));
        assert_eq!(answer("x", json!({"ok": null})).unwrap(), Value::Null);
        let e = answer("canvas.set_view_mode(col)", json!({"err": "no [data-part=\"view:col\"] on the page"})).unwrap_err().to_string();
        assert!(e.contains("canvas.set_view_mode(col)") && e.contains("view:col"), "{e}");
        assert!(answer("y", Value::Null).unwrap_err().to_string().contains("`y`"));
    }

    #[test]
    fn the_prelude_selects_by_nothing_but_the_paths_it_is_given() {
        // `'*'` walks for shadow roots; every other selector comes from a path
        let sels: Vec<&str> = PRELUDE.match_indices("querySelectorAll(").map(|(i, _)| &PRELUDE[i + 17..PRELUDE[i..].find(')').map_or(i, |j| i + j)]).collect();
        assert_eq!(sels, ["sel", "'*'"]);
        assert!(!PRELUDE.contains("querySelector("), "only querySelectorAll, over a path");
    }

    #[test]
    fn a_body_is_wrapped_with_the_prelude_and_its_errors_caught() {
        let w = wrap("one([\"[data-part=\\\"frame\\\"]\"])");
        assert!(w.starts_with("(async () => {") && w.contains("const hit = ") && w.contains("{ok: await (one("));
        assert!(w.contains("catch (e) { return {err:"));
    }
}
