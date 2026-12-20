//! THE PAGE BUS from a probe: what the renderers of a canvas page say to each other on a topic
//! (`client/bus.js`), heard the way another tab of the same canvas hears it, on the bus's
//! cross-tab channel (`fantastic:canvas:<canvas>`). A command whose only effect is a message on
//! the bus (the kernels list's `select_kernel`) is read back here.

use serde_json::Value;

use super::{js, Ui};

/// The page slot the heard messages of `topic` are kept in.
fn slot(topic: &str) -> String {
    format!(
        "__fc_bus_{}",
        topic.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
    )
}

impl<'p> Ui<'p> {
    /// Start keeping what is said on bus topic `topic` of canvas `canvas` (read with
    /// [`Ui::heard`]); a second call for the same topic keeps the first one's.
    ///
    /// # Errors
    /// The page's.
    pub async fn hear(&self, canvas: &str, topic: &str) -> crate::Result<()> {
        let k = js::lit(&slot(topic));
        let body = format!(
            "(() => {{ if (window[{k}]) return true; window[{k}] = []; const c = new BroadcastChannel({chan}); c.onmessage = (e) => {{ const m = e.data; if (m && m.topic === {t}) window[{k}].push({{data: m.data, from: m.from}}); }}; window[{k} + '_channel'] = c; return true; }})()",
            chan = js::lit(&format!("fantastic:canvas:{canvas}")),
            t = js::lit(topic),
        );
        self.run(&format!("bus.hear({topic})"), &body).await?;
        Ok(())
    }

    /// What was said on `topic` since [`Ui::hear`], in order: each message as `{data, from}`
    /// (`from`: the renderer that said it).
    ///
    /// # Errors
    /// The page's.
    pub async fn heard(&self, topic: &str) -> crate::Result<Vec<Value>> {
        let v = self
            .run(
                &format!("bus.heard({topic})"),
                &format!("window[{}] || []", js::lit(&slot(topic))),
            )
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_names_one_page_slot() {
        assert_eq!(slot("sidebar"), "__fc_bus_sidebar");
        assert_eq!(slot("a:b c"), "__fc_bus_a_b_c");
    }
}
