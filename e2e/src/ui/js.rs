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
/// * `rest(get)` — the box of what `get()` finds, once it is laid out (5 s at most) and kept its
///   place for two frames of the page: a press aimed at an element that still moves lands beside
///   it. It is asked for at each frame, so one drawn anew meanwhile is the one read;
/// * `still(get)` — `hit(get())` after `rest(get)`;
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
const rest = async (get) => {
  const frame = () => new Promise((r) => requestAnimationFrame(() => r()));
  const end = performance.now() + 5000;
  let was = '', same = 0;
  while (same < 2) {
    const b = box(get()), now = JSON.stringify(b);
    same = now === was && (b.w > 0 || performance.now() > end) ? same + 1 : 0;
    was = now;
    if (same < 2) await frame();
  }
  return box(get());
};
const still = async (get) => { await rest(get); return hit(get()); };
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
        let e = answer(
            "canvas.set_view_mode(col)",
            json!({"err": "no [data-part=\"view:col\"] on the page"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("canvas.set_view_mode(col)") && e.contains("view:col"),
            "{e}"
        );
        assert!(answer("y", Value::Null)
            .unwrap_err()
            .to_string()
            .contains("`y`"));
    }

    #[test]
    fn the_prelude_selects_by_nothing_but_the_paths_it_is_given() {
        // `'*'` walks for shadow roots; every other selector comes from a path
        let sels: Vec<&str> = PRELUDE
            .match_indices("querySelectorAll(")
            .map(|(i, _)| &PRELUDE[i + 17..PRELUDE[i..].find(')').map_or(i, |j| i + j)])
            .collect();
        assert_eq!(sels, ["sel", "'*'"]);
        assert!(
            !PRELUDE.contains("querySelector("),
            "only querySelectorAll, over a path"
        );
    }

    #[test]
    fn a_body_is_wrapped_with_the_prelude_and_its_errors_caught() {
        let w = wrap("one([\"[data-part=\\\"frame\\\"]\"])");
        assert!(
            w.starts_with("(async () => {")
                && w.contains("const hit = ")
                && w.contains("{ok: await (one(")
        );
        assert!(w.contains("catch (e) { return {err:"));
    }

    // ── the prelude's checks, run (node, over a stand-in page) ───────────────────

    /// A stand-in page for the prelude: elements with a box, a visibility, a parent and an
    /// optional shadow root; `document.elementFromPoint` answers the element `TOP` names.
    const STAND_IN: &str = r#"
class El {
  constructor(name, part, box, opts = {}) {
    this.name = name; this.tagName = 'DIV'; this.nodeType = 1; this.dataset = part ? {part} : {};
    this.b = box; this.visible = opts.visible !== false; this.kids = []; this.parentNode = null;
    this.shadowRoot = null; this.part = part; this.childNodes = [];
  }
  add(k) { k.parentNode = this; this.kids.push(k); return k; }
  getBoundingClientRect() { return {x: this.b[0], y: this.b[1], width: this.b[2], height: this.b[3]}; }
  checkVisibility() { return this.visible; }
  matches(sel) { const m = /^\[data-part="(.*)"\]$/.exec(sel); return !!m && this.part === m[1]; }
  querySelectorAll(sel) {
    const out = [];
    const walk = (e) => { for (const k of e.kids) { if (sel === '*' || k.matches(sel)) out.push(k); walk(k); } };
    walk(this);
    return out;
  }
}
const root = new El('root', null, [0, 0, 800, 600]);
globalThis.innerWidth = 800; globalThis.innerHeight = 600;
const frame = root.add(new El('frame', 'frame', [100, 100, 200, 100]));
const button = frame.add(new El('button', 'max', [110, 110, 20, 20]));
const flat = root.add(new El('flat', 'flat', [10, 10, 0, 0]));
const hidden = root.add(new El('hidden', 'hidden', [10, 10, 30, 30], {visible: false}));
const away = root.add(new El('away', 'away', [900, 10, 30, 30]));
const under = root.add(new El('under', 'under', [400, 400, 40, 40]));
const cover = root.add(new El('cover', 'cover', [390, 390, 80, 80]));
const host = root.add(new El('host', 'host', [500, 100, 100, 100]));
host.shadowRoot = new El('#shadow', null, [500, 100, 100, 100]);
host.shadowRoot.nodeType = 11; host.shadowRoot.parentNode = null; host.shadowRoot.host = host;
const inner = host.shadowRoot.add(new El('inner', 'inner', [520, 120, 40, 40]));
host.shadowRoot.elementFromPoint = (x, y) => inner;
const at = (x, y) => [inner, button, under, cover, frame, host].find((e) => { if (e === under) return false; const r = e.b; return x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]; }) || root;
globalThis.document = {querySelectorAll: (s) => root.querySelectorAll(s), elementFromPoint: (x, y) => at(x, y), activeElement: null};
"#;

    /// `cases` (JS expressions over the prelude and the stand-in) run in node: each one's
    /// `{ok}` or `{err}`, in order.
    fn in_node(cases: &[&str]) -> Vec<Value> {
        use std::io::Write as _;
        let body: Vec<String> = cases.iter().map(|c| format!("(() => {{ try {{ return {{ok: ({c})}}; }} catch (e) {{ return {{err: String(e && e.message || e)}}; }} }})()")).collect();
        let script = format!(
            "{STAND_IN}\n{PRELUDE}\nconsole.log(JSON.stringify([{}]));\n",
            body.join(",\n")
        );
        let mut child = std::process::Command::new("node")
            .arg("-")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("the prelude's checks run in node, which did not start ({e}): put node on the PATH"));
        child
            .stdin
            .take()
            .expect("a piped stdin")
            .write_all(script.as_bytes())
            .expect("the script is written");
        let out = child.wait_with_output().expect("node ran");
        assert!(
            out.status.success(),
            "node failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "node answered no JSON ({e}): {}",
                String::from_utf8_lossy(&out.stdout)
            )
        })
    }

    fn err_of(v: &Value) -> String {
        v.get("err")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("no error: {v}"))
            .to_string()
    }

    #[test]
    fn a_click_lands_only_on_the_top_drawn_element_in_the_viewport() {
        let got = in_node(&[
            "hit(button)",
            "hit(inner)",
            "hit(flat)",
            "hit(hidden)",
            "hit(away)",
            "hit(under)",
        ]);
        assert_eq!(
            got[0]["ok"],
            json!({"x": 120, "y": 120}),
            "the top element at its centre is hit: {:?}",
            got[0]
        );
        assert_eq!(
            got[1]["ok"],
            json!({"x": 540, "y": 140}),
            "an element in a shadow root is the top one through its host: {:?}",
            got[1]
        );
        assert_eq!(err_of(&got[2]), "it has no box");
        assert_eq!(err_of(&got[3]), "it is not visible");
        assert!(
            err_of(&got[4]).contains("outside the 800x600 viewport"),
            "{:?}",
            got[4]
        );
        let covered = err_of(&got[5]);
        assert!(
            covered.contains("covered by [data-part=cover]"),
            "the error names what covers it: {covered}"
        );
    }

    #[test]
    fn a_step_that_reaches_nothing_fails_and_names_the_step() {
        let got = in_node(&[
            r#"one(['[data-part="frame"]', '[data-part="max"]']).name"#,
            r#"one(['[data-part="nope"]'])"#,
            r#"one(['[data-part="frame"]', '[data-part="nope"]'])"#,
            r#"opt(() => one(['[data-part="nope"]']))"#,
        ]);
        assert_eq!(got[0]["ok"], "button");
        assert_eq!(err_of(&got[1]), r#"no [data-part="nope"] on the page"#);
        assert_eq!(
            err_of(&got[2]),
            r#"no [data-part="nope"] in [data-part="frame"]"#,
            "the miss names the steps it took"
        );
        assert_eq!(
            got[3]["ok"],
            Value::Null,
            "a read answers null where an action fails"
        );
        // the driver's step name rides on every failure
        let e = answer(
            "click [data-part=\"under\"]",
            json!({"err": err_of(&in_node(&["hit(under)"])[0])}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.starts_with("ui step `click [data-part=\"under\"]` failed: ")
                && e.contains("covered"),
            "{e}"
        );
    }
}
