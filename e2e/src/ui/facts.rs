//! The small view of an agent (`client/agent_view.js`, #1460): its head line, its pills, its rows of facts, its titled
//! sections, the rights it lists and its empty and refused states, each by its part. A view's own parts are reached with
//! [`Facts::part`] and [`Facts::keys`].

use super::{js_path, strings, Part, Ui, Q};

/// The small view in one agent's frame.
#[derive(Clone)]
pub struct Facts<'p> {
    ui: Ui<'p>,
    id: String,
}

impl<'p> Ui<'p> {
    /// The small view drawn in agent `id`'s frame.
    #[must_use]
    pub fn facts(&self, id: &str) -> Facts<'p> {
        Facts {
            ui: *self,
            id: id.to_string(),
        }
    }
}

impl<'p> Facts<'p> {
    fn path(&self, steps: &[Q]) -> Vec<Q> {
        let mut path = vec![Q::of(&self.id, "frame"), Q::part("agent-view")];
        path.extend_from_slice(steps);
        path
    }

    /// The part `name` of the view.
    #[must_use]
    pub fn part(&self, name: &str) -> Part<'p> {
        self.ui.at(&self.path(&[Q::part(name)]))
    }

    /// The first line: what the agent is about.
    #[must_use]
    pub fn title(&self) -> Part<'p> {
        self.part("view-title")
    }

    /// The pill `key` of the head.
    #[must_use]
    pub fn pill(&self, key: &str) -> Part<'p> {
        self.part(&format!("pill:{key}"))
    }

    /// The value of fact `key`.
    #[must_use]
    pub fn fact(&self, key: &str) -> Part<'p> {
        self.part(&format!("fact:{key}"))
    }

    /// How many things section `key` says it holds.
    #[must_use]
    pub fn count(&self, key: &str) -> Part<'p> {
        self.ui
            .at(&self.path(&[Q::part(&format!("section:{key}")), Q::part("section-count")]))
    }

    /// The rights listed on agent `target`.
    #[must_use]
    pub fn right(&self, target: &str) -> Part<'p> {
        self.part(&format!("right:{target}"))
    }

    /// Every right the view lists, in its order: `[agent, [[word, name, …], …]]` each (`word`: may call, may set, may
    /// create).
    ///
    /// # Errors
    /// The page's.
    pub async fn rights(&self) -> crate::Result<serde_json::Value> {
        let mut said = Vec::new();
        for target in self.keys("right").await? {
            let lines = self
                .right(&target)
                .eval("(e) => [...e.querySelectorAll('.av-line')].map((l) => [l.firstElementChild, ...l.lastElementChild.children].map((c) => c.textContent))")
                .await?;
            said.push(serde_json::json!([target, lines]));
        }
        Ok(serde_json::Value::Array(said))
    }

    /// The sentence of an empty view or section.
    #[must_use]
    pub fn empty(&self) -> Part<'p> {
        self.part("view-empty")
    }

    /// What could not be read, with the refusal's words.
    #[must_use]
    pub fn refused(&self) -> Part<'p> {
        self.part("view-refused")
    }

    /// How many controls the view has: what takes a click or the focus in it.
    ///
    /// # Errors
    /// The page's.
    pub async fn controls(&self) -> crate::Result<u64> {
        let n = self
            .ui
            .at(&self.path(&[]))
            .eval("(e) => e.querySelectorAll('button, a, input, select, textarea, [tabindex]').length")
            .await?;
        n.as_u64()
            .ok_or_else(|| format!("the controls of {}: {n}", self.id).into())
    }

    /// The keys of the keyed parts `name:<key>`, in the order they are drawn.
    ///
    /// # Errors
    /// The page's.
    pub async fn keys(&self, name: &str) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "facts.keys",
                &format!(
                    "opt(() => all({}).map((e) => e.dataset.part.slice({}))) ?? []",
                    js_path(&self.path(&[Q::keyed(name)])),
                    name.len() + 1
                ),
            )
            .await?;
        Ok(strings(&v))
    }
}
