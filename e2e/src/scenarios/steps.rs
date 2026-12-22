//! THE UI STEPS of the scenarios (#924), keyed by scenario id: only where the page is the input
//! path. A step drives the page through the semantic driver ([`Ui`]) with only data and ids;
//! what the page must then show is the scenario's `expect.page`, checked by [`super::run`].

use super::Scenario;
use crate::ui::Ui;
use std::future::Future;
use std::pin::Pin;

/// A step's run, boxed.
pub type StepFuture<'a> = Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>>;

/// A UI step.
pub type Step = for<'a> fn(&'a Ui<'a>, &'a Scenario) -> StepFuture<'a>;

/// Every UI step, by scenario id.
pub const STEPS: &[(&str, Step)] = &[("S01", s01_click_second_chat)];

/// The UI step of scenario `id`, when it has one.
#[must_use]
pub fn step(id: &str) -> Option<Step> {
    STEPS.iter().find(|(i, _)| *i == id).map(|(_, s)| *s)
}

/// S01: in fit on a canvas with no cell the page shows the agents list's first chat (it was
/// blank, #905); then a click on the chat that `data.yaml` expects the page to frame
/// (`expect.page.frames[0]`; the input path).
fn s01_click_second_chat<'a>(ui: &'a Ui<'a>, s: &'a Scenario) -> StepFuture<'a> {
    Box::pin(async move {
        let chat = clicked_chat(s)?;
        let list = ui.agents_list();
        ui.expect(
            &format!("the agents list shows chat {chat}"),
            30.0,
            || async { Ok(list.chats().await?.contains(&chat)) },
        )
        .await?;
        let first: Vec<String> = list.chats().await?.into_iter().take(1).collect();
        if first == [chat.clone()] {
            return Err(format!("chat {chat} is the first: a click on it shows nothing").into());
        }
        ui.expect(
            &format!("the page shows the first chat {first:?} before the click"),
            20.0,
            || async { Ok(ui.frames().await? == first) },
        )
        .await?;
        list.click(&chat).await
    })
}

/// The chat `s` clicks: the first id in its `expect.page.frames`.
fn clicked_chat(s: &Scenario) -> crate::Result<String> {
    s.data
        .expect
        .page
        .as_ref()
        .and_then(|p| p.get("frames"))
        .and_then(|f| f.get(0))
        .and_then(|c| c.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("{}: data.yaml has no expect.page.frames[0] to click", s.id).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s01_clicks_the_chat_its_data_expects_framed() {
        let s = crate::scenarios::load_all(&crate::scenarios::root_dir())
            .expect("scenarios")
            .into_iter()
            .find(|s| s.id == "S01")
            .expect("S01");
        assert_eq!(clicked_chat(&s).expect("chat"), "b");
    }
}
