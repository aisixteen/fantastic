//! THE SEMANTIC MANIFEST of a captured state (#927): every drawn element that carries a
//! semantic id (`data-agent`, `data-part`, the ids the UI driver queries, #921), with the agent
//! it belongs to and its rectangle on the screen, and the viewport it was drawn in.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One drawn element.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// The agent it belongs to: its own `data-agent`, else its nearest owner's (through shadow
    /// roots); `None` for the page's own parts.
    pub agent: Option<String>,
    /// Its `data-part`; `None` for an agent's own element.
    pub part: Option<String>,
    /// `[x, y, w, h]` on the screen, CSS px.
    pub rect: [f64; 4],
}

impl Part {
    /// How the spec and the notes name it: `part@agent`, `part`, or `@agent`.
    #[must_use]
    pub fn label(&self) -> String {
        match (&self.part, &self.agent) {
            (Some(p), Some(a)) => format!("{p}@{a}"),
            (Some(p), None) => p.clone(),
            (None, Some(a)) => format!("@{a}"),
            (None, None) => "?".to_string(),
        }
    }

    /// Whether `sel` names it: `part`, `@agent`, `part@agent`, or a keyed `name:` (any key).
    #[must_use]
    pub fn is(&self, sel: &str) -> bool {
        let (p, a) = match sel.split_once('@') {
            Some((p, a)) => (p, Some(a)),
            None => (sel, None),
        };
        let part_ok = p.is_empty() && self.part.is_none()
            || self
                .part
                .as_deref()
                .is_some_and(|mine| mine == p || (p.ends_with(':') && mine.starts_with(p)));
        let agent_ok = a.is_none_or(|a| self.agent.as_deref() == Some(a));
        part_ok && agent_ok
    }
}

/// One state's manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// The state's name.
    pub state: String,
    /// The viewport, `[w, h]`.
    pub viewport: [f64; 2],
    /// The drawn parts, in document order.
    pub parts: Vec<Part>,
}

/// The JS body (over [`crate::ui::js::PRELUDE`]) that reads the page's manifest: `{viewport,
/// parts}`, only the elements drawn (a box, visible).
pub const READ: &str = r"(() => {
  const owner = (e) => {
    for (let n = e; n; n = n.parentNode || n.host) {
      if (n.nodeType === 1 && n.dataset && n.dataset.agent !== undefined) return n.dataset.agent;
    }
    return null;
  };
  const parts = deep(document, '[data-agent],[data-part]').filter((e) => seen(e) === '').map((e) => {
    const b = box(e);
    return {agent: owner(e), part: e.dataset.part ?? null, rect: [b.x, b.y, b.w, b.h]};
  });
  return {viewport: [innerWidth, innerHeight], parts};
})()";

impl Manifest {
    /// The manifest of state `state` from what [`READ`] answered.
    ///
    /// # Errors
    /// The answer is not `{viewport, parts}`.
    pub fn of(state: &str, v: &Value) -> crate::Result<Self> {
        let viewport: [f64; 2] = serde_json::from_value(v["viewport"].clone())
            .map_err(|e| format!("{state}: the manifest's viewport: {e}"))?;
        let parts: Vec<Part> = serde_json::from_value(v["parts"].clone())
            .map_err(|e| format!("{state}: the manifest's parts: {e}"))?;
        Ok(Self {
            state: state.to_string(),
            viewport,
            parts,
        })
    }

    /// The parts `sel` names ([`Part::is`]).
    #[must_use]
    pub fn all(&self, sel: &str) -> Vec<&Part> {
        self.parts.iter().filter(|p| p.is(sel)).collect()
    }
}
