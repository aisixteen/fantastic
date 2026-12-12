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

/// S01: in fit on a canvas with no cell, a click on the agents list's chat `b` (the input path).
fn s01_click_second_chat<'a>(ui: &'a Ui<'a>, _s: &'a Scenario) -> StepFuture<'a> {
    Box::pin(async move {
        let list = ui.agents_list();
        ui.expect("the agents list shows chat b", 30.0, || async { Ok(list.chats().await?.iter().any(|c| c == "b")) }).await?;
        list.click("b").await
    })
}
